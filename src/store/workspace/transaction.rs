//! Prepare on an immutable snapshot. The writer lock only protects the HEAD
//! check, an optional reconciliation pass, and publication. Never use request
//! paths a second time after the snapshot may have changed.
use super::*;

struct Change {
    name: String,
    body: String,
}
struct Request<'a> {
    op: &'a str,
    from: &'a str,
    version: &'a str,
    origin: &'a str,
    target: String,
    changes: Vec<Change>,
}
fn parts(name: &str) -> Res<Vec<&str>> {
    let components: Vec<_> = name.split('.').collect();
    if components.len() > 3 || !components.iter().all(|n| module(n)) {
        return Err(usage());
    }
    if matches!(components.get(1), Some(&"deps" | &"checks")) {
        return Err(fault("E_FROZEN", "checks and deps are frozen"));
    }
    Ok(components)
}
fn plan(path: &Path) -> Res<Vec<Change>> {
    let raw = read(path, 65536)?;
    let root = path.parent().ok_or_else(usage)?;
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let mut total = 0;
    for row in raw.trim_start_matches('\u{feff}').lines() {
        let row = row.trim();
        if row.is_empty() {
            continue;
        }
        let (name, relative) = row.split_once(char::is_whitespace).ok_or_else(usage)?;
        if parts(name)?.len() != 3 || !seen.insert(name) {
            return Err(fault(
                "E_PATCH",
                "expected distinct package.module.function entries",
            ));
        }
        let relative = Path::new(relative.trim());
        if relative.as_os_str().is_empty()
            || relative
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            return Err(fault(
                "E_PATCH",
                "batch body paths must be relative to the plan",
            ));
        }
        let mut file = root.to_path_buf();
        for component in relative.components() {
            file.push(component);
            if fs::symlink_metadata(&file)
                .map_err(ioerr)?
                .file_type()
                .is_symlink()
            {
                return Err(fault("E_PATCH", "symlinks in plan paths are not supported"));
            }
        }
        let body = read(&file, MAX_FILE)?;
        total += body.len();
        if total > 2 * 1024 * 1024 || out.len() >= 64 {
            return Err(fault(
                "E_LIMIT",
                "at most 64 bodies and 2 MiB per transaction",
            ));
        }
        out.push(Change {
            name: name.to_owned(),
            body,
        });
    }
    if out.is_empty() {
        return Err(fault("E_PATCH", "empty batch"));
    }
    Ok(out)
}
impl<'a> Request<'a> {
    fn parse(op: &'a str, args: &'a [String]) -> Res<Self> {
        let [from, version, rest @ ..] = args else {
            return Err(usage());
        };
        let mut request = Self {
            op,
            from,
            version,
            origin: "-",
            target: "-".into(),
            changes: Vec::new(),
        };
        match (op, rest) {
            ("upgrade", []) => {}
            ("rollback", [old]) => request.origin = old,
            ("rollback", [old, name]) => {
                parts(name)?;
                request.origin = old;
                request.target = name.clone();
            }
            ("patch" | "merge" | "replace", [name, path]) => {
                let count = if op == "replace" { 2 } else { 3 };
                if parts(name)?.len() != count {
                    return Err(usage());
                }
                request.target = name.clone();
                request.changes.push(Change {
                    name: name.clone(),
                    body: read(Path::new(path), MAX_FILE)?,
                });
            }
            ("batch", [path]) => {
                request.changes = plan(Path::new(path))?;
                request.target = request
                    .changes
                    .iter()
                    .map(|c| c.name.as_str())
                    .collect::<Vec<_>>()
                    .join(",");
            }
            _ => return Err(usage()),
        }
        Ok(request)
    }
    fn prepare(
        &self,
        repo: &Project,
        s: &mut Session,
        prior_proofs: Option<&Proofs>,
    ) -> Res<(State, Stats, Proofs)> {
        let rebased = self.from != repo.version;
        if self.op != "merge" && rebased {
            return Err(stale());
        }
        if repo.legacy.contains(&repo.version) != (self.op == "upgrade") {
            return Err(fault(
                "E_POLICY",
                "only an older workspace awaiting full verification can use ws upgrade DIR BASE NEW",
            ));
        }
        if rebased && repo.legacy.contains(self.from) {
            return Err(conflict());
        }
        if self.op != "try-patch" {
            repo.check(self.version)?;
        }
        let mut overlay = BTreeMap::new();
        let mut staged = Vec::new();
        let prior = repo.state(&repo.version)?;
        let mut state = prior.clone();
        let mut changed = BTreeSet::new();
        if self.op == "upgrade" {
            // All sources and checks come from the verified predecessor.
            // Recompute every output and report using this executable.
        } else if self.op == "rollback" {
            let old = repo.state(self.origin)?;
            if self.target == "-" {
                state = old
            } else {
                let names = parts(&self.target)?;
                let p = names[0];
                let mut files = sources(repo, &prior, p)?;
                let old = sources(repo, &old, p)?;
                match names.as_slice() {
                    [_] => files = old,
                    [_, m] => {
                        *files.get_mut(*m).ok_or_else(unknown)? =
                            old.get(*m).ok_or_else(unknown)?.clone()
                    }
                    [_, m, f] => {
                        let body = crate::patch::read_body(old.get(*m).ok_or_else(unknown)?, f)?;
                        let src = files.get_mut(*m).ok_or_else(unknown)?;
                        *src = crate::patch::replace(src, f, body)?;
                    }
                    _ => return Err(usage()),
                }
                // The signed proposal path has its own object store phase.
                let key = if repo.policy.owned() {
                    pack(&repo.base, &files)?
                } else {
                    let bytes = packed(&files)?;
                    let key = hash(bytes.as_bytes());
                    staged.push(bytes);
                    overlay.insert(p.to_owned(), files);
                    key
                };
                state.get_mut(p).ok_or_else(unknown)?.src = key;
                changed.insert(p.to_owned());
            }
        } else {
            let mut pending = BTreeMap::<String, Sources>::new();
            for c in &self.changes {
                let names = parts(&c.name)?;
                let (p, m) = (names[0], names[1]);
                if !pending.contains_key(p) {
                    pending.insert(p.to_owned(), sources(repo, &prior, p)?);
                }
                let source = pending
                    .get_mut(p)
                    .and_then(|files| files.get_mut(m))
                    .ok_or_else(unknown)?;
                if self.op == "replace" {
                    if crate::patch::names(source) != crate::patch::names(&c.body) {
                        return Err(fault("E_FROZEN", "workspace function set is frozen"));
                    }
                    *source = c.body.clone();
                } else {
                    let f = names[2];
                    if rebased {
                        let before = sources(repo, &repo.state(self.from)?, p)?;
                        crate::patch::unchanged(before.get(m).ok_or_else(conflict)?, source, f)?;
                    }
                    *source = crate::patch::replace(source, f, &c.body)?;
                }
            }
            let group = self.op == "try-patch"
                || (!repo.policy.owned()
                    && matches!(self.op, "patch" | "batch" | "replace")
                    && pending.len() <= 6);
            for (p, files) in pending {
                let id = if group {
                    let bytes = packed(&files)?;
                    let key = hash(bytes.as_bytes());
                    if self.op != "try-patch" {
                        staged.push(bytes)
                    }
                    overlay.insert(p.clone(), files);
                    key
                } else {
                    pack(&repo.base, &files)?
                };
                state.get_mut(&p).ok_or_else(unknown)?.src = id;
                changed.insert(p);
            }
        }
        let order = repo.graph.affected(&changed);
        let mut proofs = Proofs::new();
        let mut stats = verify(
            repo,
            &mut state,
            Some(&prior),
            order,
            self.op,
            s,
            prior_proofs,
            &mut proofs,
            (!overlay.is_empty()).then_some(&overlay),
        )?;
        if s.live && matches!(self.op, "patch" | "rollback") {
            if let Some((package, files)) = overlay.pop_first() {
                stats.snapshot = Some(Snapshot {
                    id: state[&package].src.clone(),
                    package,
                    files,
                });
            }
        }
        stats.staged.extend(staged);
        Ok((state, stats, proofs))
    }
}
/// A preview verifies the union of affected packages but never creates a
/// version, approval, source object or evidence object. Re-evaluate on publish.
pub(super) fn preview(repo: &Project, args: &[String], s: &mut Session) -> Res<String> {
    let [from, name, path] = args else {
        return Err(usage());
    };
    if from != &repo.version {
        return Err(stale());
    }
    if parts(name)?.len() != 3 {
        return Err(usage());
    }
    let req = Request {
        op: "try-patch",
        from,
        version: "-",
        origin: "-",
        target: name.clone(),
        changes: vec![Change {
            name: name.clone(),
            body: read(Path::new(path), MAX_FILE)?,
        }],
    };
    let (state, stats, _) = req.prepare(repo, s, None)?;
    if head(&repo.base)? != repo.chain.raw.last().ok_or_else(corrupted)?.0 {
        return Err(stale());
    }
    Ok(format!(
        r#""base":{},"published":false,"candidate_state":{},"value":{},{}"#,
        quoted(from),
        quoted(&hash(encode(&state).as_bytes())),
        state[&repo.graph.root].value,
        stats.render(&repo.graph, &state)
    ))
}
pub(super) fn edit(base: PathBuf, op: &str, args: &[String], s: &mut Session) -> Res<String> {
    crate::require_dual()?;
    let begin = Instant::now();
    let mut repo = s.open(&base)?;
    if repo.policy.owned() {
        return Err(fault(
            "E_OWNER",
            "owned workspace changes need ws propose and ws apply",
        ));
    }
    let (args, auth) = match (op, args) {
        ("upgrade", [_, _, flag, owner]) if flag == "--owner" => {
            (&args[..2], authority::enroll(Some(Path::new(owner)))?)
        }
        _ => (args, "-".into()),
    };
    let req = Request::parse(op, args)?;
    // Only a strict edit of the same package immediately after our own
    // publication may overlap reading its source object with verification.
    // Re-open the chain first. Wait for a byte-exact disk check before locking.
    if matches!(op, "patch" | "rollback") && req.from == repo.version {
        if let Some((head, last)) = s.latest.take() {
            if repo.chain.raw.last().is_some_and(|entry| entry.0 == head)
                && req.target.split('.').next() == Some(last.package.as_str())
            {
                repo.snapshot = Some(last);
            }
        }
    }
    let (mut state, mut stats, proofs) = if let Some(last) = &repo.snapshot {
        std::thread::scope(|scope| {
            let read = scope.spawn(|| unpack(&base, &last.id));
            let candidate = req.prepare(&repo, s, None);
            if read
                .join()
                .map_err(|_| fault("E_WORKER", "source read failed"))??
                != last.files
            {
                return Err(corrupted());
            }
            candidate
        })?
    } else {
        req.prepare(&repo, s, None)?
    };
    let speculative = begin.elapsed().as_micros();
    let wait = Instant::now();
    let guard = acquire(&base)?;
    let waited = wait.elapsed().as_micros();
    let since_lock = Instant::now();
    let mut retries = 0;
    let mut extra = 0;
    if head(&base)? != repo.chain.raw.last().ok_or_else(corrupted)?.0 {
        if op != "merge" {
            return Err(stale());
        }
        let next = s.open(&base)?;
        if next.chain.raw.first() != repo.chain.raw.first() || next.digest != repo.digest {
            return Err(fault("E_OWNER", "workspace identity changed"));
        }
        retries = 1;
        repo = next;
        (state, stats, _) = req.prepare(&repo, s, Some(&proofs))?;
        extra = proofs.len() - stats.carried;
    }
    let v = req.version;
    let key = repo.publish(
        v,
        op,
        &req.target,
        req.from,
        req.origin,
        &state,
        &auth,
        &stats.staged,
    )?;
    drop(guard);
    s.latest = stats
        .snapshot
        .take()
        .and_then(|last| repo.chain.raw.last().map(|(id, _)| (id.clone(), last)));
    let locked = since_lock.elapsed().as_micros();
    let rebased = req.from != repo.version;
    let mut out = format!(
        r#"{},{},"rebased":{rebased}"#,
        summary(v, &key, &repo, &state),
        stats.render(&repo.graph, &state)
    );
    if op == "batch" {
        out += &format!(r#","edits":{}"#, req.changes.len());
    }
    if !crate::compact() {
        out += &format!(
            r#","parent":{},"wait_us":{waited},"speculative_us":{speculative},"lock_us":{locked},"retries":{retries},"carried":{},"discarded":{extra}"#,
            quoted(&repo.version),
            stats.carried
        )
    }
    Ok(out)
}

/// Both phases take the operation and original arguments. Never publish
/// prevalidated objects just because the caller supplies a signed file.
pub(super) fn signed(base: PathBuf, phase: &str, args: &[String], s: &mut Session) -> Res<String> {
    crate::require_dual()?;
    let [keyfile, receipt, op, from, version, rest @ ..] = args else {
        return Err(usage());
    };
    let mut repo = s.open(&base)?;
    if !repo.policy.owned() {
        return Err(fault("E_OWNER", "this workspace has no enrolled Owner"));
    }
    if from != &repo.version && op != "merge" {
        return Err(stale());
    }
    repo.check(version)?;
    if repo.legacy.contains(&repo.version) != (op == "upgrade") {
        return Err(fault(
            "E_POLICY",
            "old signed workspaces require an owner-approved upgrade",
        ));
    }
    let public = authority::public(keyfile)?;
    let prior = repo.state(&repo.version)?;
    let mut count = 0;
    let (target, origin, state, stats) = match op.as_str() {
        "grant" | "revoke" => {
            let [package, path] = rest else {
                return Err(usage());
            };
            if !repo.graph.deps.contains_key(package) {
                return Err(unknown());
            }
            repo.policy.access(&public, op, package)?;
            let delegate = authority::public(path)?;
            (
                package.clone(),
                governance::hex(&delegate),
                prior.clone(),
                None,
            )
        }
        "patch" | "merge" | "batch" | "rollback" | "replace" | "upgrade" => {
            let request = Request::parse(op, &args[3..])?;
            repo.policy.access(&public, op, &request.target)?;
            let (result, stats, _) = request.prepare(&repo, s, None)?;
            count = request.changes.len();
            (
                request.target,
                request.origin.to_owned(),
                result,
                Some(stats),
            )
        }
        _ => return Err(usage()),
    };
    let state_id = hash(encode(&state).as_bytes());
    let parent = repo.chain.raw.last().ok_or_else(corrupted)?.0.clone();
    let msg = repo.policy.message(
        &public,
        &authority::Transition {
            parent: &parent,
            graph: &repo.digest,
            op,
            from,
            version,
            target: &target,
            origin: &origin,
            before: &prior,
            after: &state,
            prior_key: repo.key(&repo.version)?,
            key: &state_id,
        },
    )?;
    let mut out = summary(version, &state_id, &repo, &state);
    if let Some(stats) = stats {
        out += &format!(",{}", stats.render(&repo.graph, &state));
    } else {
        out += r#","verified":0"#;
    }
    out += &format!(
        r#","parent":{},"operation":{},"target":{},"rebased":{},"proposal_sha256":{},"signer_sha256":{}"#,
        quoted(&repo.version),
        quoted(op),
        quoted(&target),
        from != &repo.version,
        quoted(&hash(msg.as_bytes())),
        quoted(&hash(&public))
    );
    if op == "batch" {
        out += &format!(r#","edits":{count}"#);
    }
    let approved = if phase == "apply" {
        Some(authority::approval(&public, receipt, &msg)?)
    } else {
        None
    };
    let _guard = acquire(&base)?;
    // No silent rebase of a signed request. A concurrent parent change
    // requires a new proposal and an approval of the resulting snapshot.
    if head(&base)? != parent {
        return Err(stale());
    }
    if let Some(auth) = approved {
        repo.publish(version, op, &target, from, &origin, &state, &auth, &[])?;
        out += r#","published":true"#;
    } else {
        write_new(Path::new(receipt), &msg)?;
        out += r#","published":false"#;
    }
    Ok(out)
}
