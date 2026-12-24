//! Persistent content-addressed snapshots. Only HEAD publishes a release.
//! The host owns this directory. SHA-256 checks identity, not authorship.
use crate::{
    digest::hash,
    fault, ioerr, list, quoted,
    worker::{Verdict, Worker},
    Res, Sources, MAX_FILE, MAX_INPUT, MAX_MODULES,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};
const HISTORY_LIMIT: usize = 10_000;
fn corrupted() -> String {
    fault("E_INTEGRITY", "invalid release chain or object digest")
}
fn valid_id(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
fn label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}
fn module(s: &str) -> bool {
    if s.is_empty()
        || s.len() > 128
        || s.as_bytes()[0].is_ascii_digit()
        || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return false;
    }
    let name = s.to_ascii_uppercase();
    if matches!(name.as_str(), "AUX" | "NUL" | "PRN" | "CON") {
        return false;
    }
    !(name.len() == 4
        && (name.starts_with("COM") || name.starts_with("LPT"))
        && name.as_bytes()[3].is_ascii_digit())
}
fn read(path: &Path, limit: usize) -> Res<String> {
    let meta = fs::symlink_metadata(path).map_err(ioerr)?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return Err(fault(
            "E_LIMIT",
            "expected a regular file within the size limit",
        ));
    }
    let mut data = String::new();
    File::open(path)
        .map_err(ioerr)?
        .take((limit + 1) as u64)
        .read_to_string(&mut data)
        .map_err(ioerr)?;
    if data.len() > limit {
        return Err(fault("E_LIMIT", "file exceeds size limit"));
    }
    Ok(data)
}
pub fn input(path: &Path) -> Res<(String, String)> {
    let name = path.file_stem().and_then(|x| x.to_str()).unwrap_or("");
    if path.extension().and_then(|x| x.to_str()) != Some("deep") || !module(name) {
        return Err(fault(
            "E_MODULE",
            "expected a valid module name and .deep extension",
        ));
    }
    Ok((name.to_owned(), read(path, MAX_FILE)?))
}
fn write_new(path: &Path, s: &str) -> Res<()> {
    let mut f = File::create_new(path).map_err(ioerr)?;
    f.write_all(s.as_bytes()).map_err(ioerr)?;
    f.sync_all().map_err(ioerr)
}
fn head(base: &Path) -> Res<String> {
    let p = base.join("HEAD");
    if !p.try_exists().map_err(ioerr)? {
        return Ok("-".into());
    }
    let id = read(&p, 64)?;
    if !valid_id(&id) {
        return Err(corrupted());
    }
    Ok(id)
}
fn object(base: &Path, id: &str) -> Res<String> {
    sized_object(base, id, MAX_FILE)
}
fn sized_object(base: &Path, id: &str, limit: usize) -> Res<String> {
    if !valid_id(id) {
        return Err(corrupted());
    }
    let data = read(&base.join("objects").join(id), limit)?;
    if hash(data.as_bytes()) != id {
        return Err(corrupted());
    }
    Ok(data)
}
fn put(base: &Path, data: &str) -> Res<String> {
    let id = hash(data.as_bytes());
    let path = base.join("objects").join(&id);
    if path.try_exists().map_err(ioerr)? {
        sized_object(base, &id, data.len())?;
    } else {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let serial = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = base
            .join("objects")
            .join(format!("tmp-{}-{serial}-{id}", std::process::id()));
        write_new(&tmp, data)?;
        if let Err(e) = fs::rename(&tmp, &path) {
            // Another preparer may have materialized the identical object.
            let _ = fs::remove_file(&tmp);
            if !path.is_file() {
                return Err(ioerr(e));
            }
            sized_object(base, &id, data.len())?;
        }
    }
    Ok(id)
}
fn lock(base: &Path) -> Res<File> {
    let f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(base.join("LOCK"))
        .map_err(ioerr)?;
    f.try_lock()
        .map_err(|_| fault("E_BUSY", "another publisher is active; reload and retry"))?;
    Ok(f)
}
fn stale() -> String {
    fault(
        "E_STALE",
        "base is not current; reload the project before publishing",
    )
}
mod governance;
pub(crate) mod workspace;
pub(crate) fn conflict() -> String {
    fault(
        "E_CONFLICT",
        "the target declaration or acceptance baseline changed; review the latest version",
    )
}
#[derive(Default)]
struct Chain {
    raw: Vec<(String, String)>,
    indexed: usize,
}
impl Chain {
    fn open(base: &Path, mut full: bool, limit: usize) -> Res<Self> {
        let mut id = head(base)?;
        if id == "-" {
            return Err(fault(
                "E_PROJECT",
                "no release; initialize this project first",
            ));
        }
        let mut loose = Vec::new();
        let mut bytes = 0usize;
        let mut raw = Vec::new();
        while id != "-" {
            if loose.len() >= limit {
                return Err(corrupted());
            }
            if !full && crate::history_index::available(base, &id) {
                if let Some(prefix) = crate::history_index::load(base, &id) {
                    if bytes + prefix.iter().map(|x| x.1.len()).sum::<usize>()
                        > crate::history_index::MAX_TOTAL
                    {
                        return Err(fault("E_LIMIT", "history byte budget exhausted"));
                    }
                    raw = prefix;
                    break;
                }
                // A damaged pack must not trigger quadratic retries for older prefixes.
                full = true;
            }
            let text = object(base, &id)?;
            bytes += text.len();
            if bytes > 512 * 1024 * 1024 {
                return Err(fault("E_LIMIT", "history byte budget exhausted"));
            }
            let prev = text
                .lines()
                .next()
                .and_then(|x| x.split_ascii_whitespace().nth(2))
                .ok_or_else(corrupted)?
                .to_owned();
            loose.push((id, text));
            id = prev;
        }
        let indexed = raw.len();
        if indexed + loose.len() > limit {
            return Err(corrupted());
        }
        raw.extend(loose.into_iter().rev());
        Ok(Self { raw, indexed })
    }
    fn push(&mut self, base: &Path, id: String, text: String) {
        self.raw.push((id, text));
        let n = self.raw.len();
        // The atomic HEAD change already succeeded. Acceleration is best effort.
        if crate::history_index::due(n) {
            let _ = crate::history_index::append(
                base,
                n,
                &self.raw[n - crate::history_index::STRIDE..],
            );
        }
    }
    fn report(&self, base: &Path, v: &str, write: bool) -> Res<String> {
        if write {
            let _guard = lock(base)?;
            if head(base)? != self.raw.last().ok_or_else(corrupted)?.0 {
                return Err(stale());
            }
            crate::history_index::checkpoint(base, &self.raw)?;
        }
        Ok(format!(
            r#""head":{},"version_count":{},"indexed":{},"loose":{},"written":{write}"#,
            quoted(v),
            self.raw.len(),
            self.indexed,
            self.raw.len() - self.indexed
        ))
    }
}
fn full_scan(op: &str, args: &[String]) -> Res<bool> {
    match (op, args) {
        ("checkpoint", []) => Ok(true),
        ("index-info", []) => Ok(false),
        ("index-info", [opt]) if opt == "--full" => Ok(true),
        _ => Err(crate::usage()),
    }
}

use governance::Authority;

fn source_dir(dir: &Path) -> Res<Sources> {
    if !dir.is_dir() {
        return Err(fault("E_PROJECT", "expected a source directory"));
    }
    let mut files = Sources::new();
    for entry in fs::read_dir(dir).map_err(ioerr)? {
        let p = entry.map_err(ioerr)?.path();
        if p.extension().and_then(|e| e.to_str()) == Some("deep") {
            let (name, source) = input(&p)?;
            files.insert(name, source);
            if files.len() > MAX_MODULES
                || files.values().map(String::len).sum::<usize>() > MAX_INPUT
            {
                return Err(fault("E_LIMIT", "too many or too large modules"));
            }
        }
    }
    Ok(files)
}
fn source_id(files: &BTreeMap<String, String>) -> String {
    let mut manifest = String::new();
    for (module, id) in files {
        manifest += &format!("{module} {id}\n");
    }
    hash(manifest.as_bytes())
}
struct Release {
    evidence: Option<String>,
    owned: bool,
    baseline: usize,
    id: String,
    version: String,
    action: String,
    files: BTreeMap<String, String>,
}
impl Release {
    fn decode(id: String, text: &str) -> Res<(String, Self)> {
        let mut lines = text.lines();
        let h: Vec<_> = lines.next().unwrap_or("").split_whitespace().collect();
        let (kind, version, parent, action, evidence) = match h.as_slice() {
            [k @ ("deep-1" | "deep-2"), v, p, a] => (k, v, p, a, None),
            [k @ ("deep-3" | "deep-4"), v, p, a, "tests=passed", "proof=not_proven", e]
                if valid_id(e) =>
            {
                (k, v, p, a, Some(e.to_string()))
            }
            _ => return Err(corrupted()),
        };
        if !label(version) || (*parent != "-" && !valid_id(parent)) || action.len() > 256 {
            return Err(corrupted());
        }
        let mut files = BTreeMap::new();
        for row in lines {
            let (n, d) = row.split_once(' ').ok_or_else(corrupted)?;
            if !module(n) || !valid_id(d) || files.insert(n.into(), d.into()).is_some() {
                return Err(corrupted());
            }
        }
        if files.is_empty() || files.len() > MAX_MODULES {
            return Err(corrupted());
        }
        Ok((
            parent.to_string(),
            Self {
                id,
                owned: matches!(*kind, "deep-2" | "deep-4"),
                evidence,
                baseline: 0,
                version: version.to_string(),
                action: action.to_string(),
                files,
            },
        ))
    }
    fn sources(&self, base: &Path) -> Res<Sources> {
        let mut out = Sources::new();
        let mut total = 0;
        for (n, d) in &self.files {
            let src = object(base, d)?;
            total += src.len();
            if total > MAX_INPUT {
                return Err(corrupted());
            }
            out.insert(n.clone(), src);
        }
        Ok(out)
    }
}
pub struct Repo {
    base: PathBuf,
    history: Vec<Release>,
    chain: Chain,
    worker: Option<Worker>,
    worker_path: PathBuf,
    authority: Authority,
}
mod packages;
mod tasks;
pub(crate) use packages::package;
impl Repo {
    pub fn init(dir: &Path, version: &str) -> Res<String> {
        Self::init_with(dir, version, None, &std::env::current_exe().map_err(ioerr)?)
    }
    pub fn init_with(dir: &Path, version: &str, key: Option<&Path>, exe: &Path) -> Res<String> {
        crate::require_dual()?;
        if !dir.is_dir() {
            return Err(fault("E_PROJECT", "init expects a source directory"));
        }
        let base = dir.join(".deep");
        if base.join("HEAD").try_exists().map_err(ioerr)? {
            return Err(fault("E_EXISTS", "already initialized"));
        }
        let files = source_dir(dir)?;
        let (authority, action) = Authority::init(key)?;
        let mut worker = Worker::at(exe)?;
        worker.enable_cache(&base.join("cache"));
        worker.ask(b'P', &files)?;
        let fields = worker.validate(&files)?;
        fs::create_dir_all(base.join("objects")).map_err(ioerr)?;
        fs::create_dir_all(base.join("revoked")).map_err(ioerr)?;
        Self {
            base,
            history: vec![],
            chain: Chain::default(),
            worker: Some(worker),
            worker_path: exe.into(),
            authority,
        }
        .publish(version, &action, &files, fields)
    }
    pub fn open(dir: &Path) -> Res<Self> {
        Self::open_with(dir, &std::env::current_exe().map_err(ioerr)?)
    }
    pub fn open_with(dir: &Path, exe: &Path) -> Res<Self> {
        Self::open_mode(dir, exe, false)
    }
    pub fn index(dir: &Path, op: &str, args: &[String]) -> Res<String> {
        let repo = Self::open_mode(
            dir,
            &std::env::current_exe().map_err(ioerr)?,
            full_scan(op, args)?,
        )?;
        repo.chain
            .report(&repo.base, repo.version(), op == "checkpoint")
    }
    fn open_mode(dir: &Path, exe: &Path, full: bool) -> Res<Self> {
        let base = dir.join(".deep");
        let chain = Chain::open(&base, full, HISTORY_LIMIT)?;
        let mut history = Vec::new();
        let mut names = BTreeSet::new();
        let mut prev = "-";
        for (id, data) in &chain.raw {
            let (parent, r) = Release::decode(id.clone(), data)?;
            if prev != parent || !names.insert(r.version.clone()) {
                return Err(corrupted());
            }
            prev = id;
            history.push(r)
        }
        let authority = Authority::replay(&base, &mut history)?;
        Ok(Self {
            base,
            history,
            chain,
            worker: None,
            worker_path: exe.into(),
            authority,
        })
    }
    pub fn project_id(&self) -> &str {
        &self.history[0].id
    }
    pub fn version(&self) -> &str {
        &self.latest().version
    }
    fn latest(&self) -> &Release {
        self.history.last().unwrap()
    }
    fn find(&self, v: &str) -> Res<&Release> {
        self.history
            .iter()
            .rev()
            .find(|r| r.version == v)
            .ok_or_else(|| fault("E_VERSION", format!("unknown release: {v}")))
    }
    pub fn summary(&self) -> String {
        format!(
            r#""head":{},"version_count":{}"#,
            quoted(self.version()),
            self.history.len()
        )
    }
    fn check_sources(&self, s: &Sources) -> Res<()> {
        for src in s.values() {
            self.authority.allowed(&self.base, &hash(src.as_bytes()))?
        }
        Ok(())
    }
    fn validate(&mut self, s: &Sources) -> Res<Verdict> {
        for src in s.values() {
            self.authority.allowed(&self.base, &hash(src.as_bytes()))?
        }
        if self.worker.is_none() {
            let mut w = Worker::at(&self.worker_path)?;
            w.enable_cache(&self.base.join("cache"));
            w.ask(
                b'P',
                &self.history[self.latest().baseline].sources(&self.base)?,
            )?;
            self.worker = Some(w);
        }
        self.worker.as_mut().unwrap().validate(s)
    }
    fn publish(&mut self, v: &str, action: &str, s: &Sources, fields: Verdict) -> Res<String> {
        self.publish_with_receipt(v, action, s, fields, None)
    }
    fn publish_with_receipt(
        &mut self,
        v: &str,
        action: &str,
        s: &Sources,
        fields: Verdict,
        receipt: Option<&str>,
    ) -> Res<String> {
        crate::require_dual()?;
        if !label(v) || self.find(v).is_ok() {
            return Err(fault("E_LABEL", "invalid or duplicate release label"));
        }
        if self.history.len() >= HISTORY_LIMIT {
            return Err(fault("E_LIMIT", "release limit reached"));
        }
        let prev = self.history.last();
        let parent = prev.map_or("-", |r| &r.id);
        let _guard = lock(&self.base)?;
        if head(&self.base)? != parent {
            return Err(stale());
        }
        if let Some(data) = receipt {
            let digest = put(&self.base, data)?;
            if action.strip_prefix("unrevoke.") != Some(&digest) {
                return Err(corrupted());
            }
        }
        let mut files = BTreeMap::new();
        let mut changed = Vec::new();
        let owned = self.authority.key.is_some();
        let kind = if owned { "deep-4" } else { "deep-3" };
        if fields.evidence.is_empty() {
            return Err(fault("E_WORKER", "missing dual verification record"));
        }
        let mut text = String::new();
        let baseline = if action.starts_with("rebaseline.") {
            self.history.len()
        } else {
            prev.map_or(0, |r| r.baseline)
        };
        if action.len() > 256 {
            return Err(fault("E_LIMIT", "release action too long"));
        }
        for (n, src) in s {
            let id = put(&self.base, src)?;
            self.authority.allowed(&self.base, &id)?;
            if prev.and_then(|r| r.files.get(n)) != Some(&id) {
                changed.push(n.clone())
            }
            text += &format!("{n} {id}\n");
            files.insert(n.clone(), id);
        }
        if let Some(old) = prev {
            changed.extend(
                old.files
                    .keys()
                    .filter(|k| !files.contains_key(*k))
                    .cloned(),
            );
        }
        // Store the deterministic report before the release that refers to it.
        // No timings, session flags, cache statistics or old probe results enter it.
        let record = format!("{}\n{}", source_id(&files), fields.evidence);
        let evidence = put(&self.base, &record)?;
        let text = format!(
            "{kind} {v} {parent} {action} tests=passed proof=not_proven {evidence}\n{text}"
        );
        if self.chain.raw.iter().map(|x| x.1.len()).sum::<usize>() + text.len()
            > crate::history_index::MAX_TOTAL
        {
            return Err(fault("E_LIMIT", "history byte budget exhausted"));
        }
        let id = put(&self.base, &text)?;
        let tmp = self.base.join(format!("HEAD-{}-{id}", std::process::id()));
        write_new(&tmp, &id)?;
        fs::rename(tmp, self.base.join("HEAD")).map_err(ioerr)?;
        self.chain.push(&self.base, id.clone(), text);
        self.history.push(Release {
            id: id.clone(),
            owned,
            evidence: Some(evidence.clone()),
            baseline,
            version: v.into(),
            action: action.into(),
            files,
        });
        if crate::compact() {
            return Ok(format!(
                "\"version\":{},\"changed\":{},{fields}",
                quoted(v),
                list(&changed)
            ));
        }
        Ok(format!(
            "\"version\":{},\"release\":{},\"evidence_id\":\"{evidence}\",\"changed\":{},{fields}",
            quoted(v),
            quoted(&id),
            list(&changed)
        ))
    }
    fn merge(&mut self, base: &str, version: &str, name: &str, path: &str) -> Res<String> {
        crate::require_dual()?;
        let (m, f) = name.split_once('.').ok_or_else(crate::usage)?;
        if m == "checks" {
            return Err(fault("E_FROZEN", "checks are frozen"));
        }
        let body = read(Path::new(path), MAX_FILE)?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let mut next =
                Self::open_with(self.base.parent().ok_or_else(corrupted)?, &self.worker_path)?;
            if next.project_id() != self.project_id() {
                return Err(fault("E_OWNER", "project identity mismatch"));
            }
            let old = next.find(base)?;
            if old.baseline != next.latest().baseline {
                return Err(conflict());
            }
            let prior = object(&next.base, old.files.get(m).ok_or_else(conflict)?)?;
            next.authority
                .allowed(&next.base, &hash(prior.as_bytes()))?;
            let mut src = next.latest().sources(&next.base)?;
            let current = src.get_mut(m).ok_or_else(conflict)?;
            crate::patch::unchanged(&prior, current, f)?;
            *current = crate::patch::replace(current, f, &body)?;
            let rebased = next.version() != base;
            let fields = next.validate(&src)?;
            match next.publish(version, "merge", &src, fields) {
                Ok(out) => {
                    *self = next;
                    return Ok(format!(r#""rebased":{rebased},{out}"#));
                }
                Err(e)
                    if (e.contains("\"E_BUSY\"") || e.contains("\"E_STALE\""))
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(4))
                }
                Err(e) => return Err(e),
            }
        }
    }
    pub fn command(&mut self, op: &str, args: &[String]) -> Res<String> {
        if let ("merge", [base, version, name, path]) = (op, args) {
            return self.merge(base, version, name, path);
        }
        if head(&self.base)? != self.latest().id {
            return Err(stale());
        }
        match (op, args) {
            ("evidence", []) | ("evidence", [_]) => {
                let r = if let Some(v) = args.first() {
                    self.find(v)?
                } else {
                    self.latest()
                };
                let prefix = format!(
                    r#""version":{},"release":{},"baseline":{}"#,
                    quoted(&r.version),
                    quoted(&r.id),
                    quoted(&self.history[r.baseline].version)
                );
                let Some(eid) = &r.evidence else {
                    return Ok(format!(
                        r#"{prefix},"recorded":false,"tests_status":"unknown","proof":"unknown""#
                    ));
                };
                let record = sized_object(&self.base, eid, 4 * 1024 * 1024 + 65)?;
                let mut lines = record.lines();
                let (Some(source), Some(summary), Some(details), None) =
                    (lines.next(), lines.next(), lines.next(), lines.next())
                else {
                    return Err(corrupted());
                };
                // Both record headers are readable: older releases wrote
                // "compiler", current releases write the evidence format id.
                if source != source_id(&r.files)
                    || !(summary.starts_with("\"compiler\":")
                        || summary.starts_with("\"evidence\":"))
                    || !details.starts_with("\"tests\":")
                {
                    return Err(corrupted());
                }
                let mut fields =
                    format!(r#"{prefix},"recorded":true,"evidence_id":"{eid}",{summary}"#);
                if !crate::compact() {
                    fields.push(',');
                    fields.push_str(details)
                }
                Ok(fields)
            }
            ("invoke", [_, _, ..])
            | ("probe", [_, _, _])
            | ("probe", [_, _, _, _, _])
            | ("prove" | "context", [_] | [_, _])
            | ("impact", [_])
            | ("impact", [_, _]) => {
                let probing = op == "probe";
                if probing {
                    crate::require_dual()?
                }
                let r = if op == "invoke" {
                    self.find(&args[0])?
                } else if !probing && args.len() == 2 {
                    self.find(&args[1])?
                } else {
                    self.latest()
                };
                let version = quoted(&r.version);
                let s = r.sources(&self.base)?;
                self.check_sources(&s)?;
                let mode = match op {
                    "invoke" => b'U',
                    "probe" => b'Q',
                    "prove" => b'T',
                    "context" => b'X',
                    _ => b'I',
                };
                let request = if op == "invoke" {
                    &args[1..]
                } else if probing {
                    args
                } else {
                    &args[..1]
                };
                let fields = if r.baseline != self.latest().baseline {
                    let mut w = Worker::at(&self.worker_path)?;
                    w.enable_cache(&self.base.join("cache"));
                    w.ask(b'P', &self.history[r.baseline].sources(&self.base)?)?;
                    w.request(mode, &s, request)?
                } else {
                    if self.worker.is_none() {
                        let mut w = Worker::at(&self.worker_path)?;
                        w.enable_cache(&self.base.join("cache"));
                        w.ask(b'P', &self.history[r.baseline].sources(&self.base)?)?;
                        self.worker = Some(w);
                    }
                    self.worker.as_mut().unwrap().request(mode, &s, request)?
                };
                Ok(format!(r#""version":{version},{fields}"#))
            }
            ("run" | "audit", []) | ("run" | "audit", [_]) => {
                if op == "audit" {
                    crate::require_dual()?
                }
                let r = if args.is_empty() {
                    self.latest()
                } else {
                    self.find(&args[0])?
                };
                let ver = quoted(&r.version);
                let audit = if op == "audit" {
                    let id = r.evidence.as_ref().ok_or_else(|| {
                        fault("E_POLICY", "this legacy release has no verification record")
                    })?;
                    let record = sized_object(&self.base, id, 4 * 1024 * 1024 + 65)?;
                    Some((source_id(&r.files), record))
                } else {
                    None
                };
                let s = r.sources(&self.base)?;
                let fields = if r.baseline == self.latest().baseline {
                    self.validate(&s)?
                } else {
                    // Historical reads must never repin the live worker.
                    for src in s.values() {
                        self.authority.allowed(&self.base, &hash(src.as_bytes()))?
                    }
                    let mut w = Worker::at(&self.worker_path)?;
                    w.enable_cache(&self.base.join("cache"));
                    w.ask(b'P', &self.history[r.baseline].sources(&self.base)?)?;
                    w.validate(&s)?
                };
                if let Some((digest, record)) = audit {
                    if record != format!("{digest}\n{}", fields.evidence) {
                        return Err(fault("E_INTEGRITY", "replay and recorded evidence differ"));
                    }
                    return Ok(format!(
                        r#""version":{ver},"evidence_match":true,"proof":"not_proven",{fields}"#
                    ));
                }
                Ok(format!("\"version\":{ver},{fields}"))
            }
            ("body", [name]) | ("body", [name, _]) => {
                let r = if let Some(v) = args.get(1) {
                    self.find(v)?
                } else {
                    self.latest()
                };
                let (m, f) = name.split_once('.').ok_or_else(crate::usage)?;
                let id = r
                    .files
                    .get(m)
                    .ok_or_else(|| fault("E_MODULE", "unknown module"))?;
                let src = object(&self.base, id)?;
                let text = crate::patch::read_body(&src, f)?;
                Ok(format!(
                    r#""version":{},"function":{},"body":{}"#,
                    quoted(&r.version),
                    quoted(name),
                    quoted(text)
                ))
            }
            ("patch", [base, _, name, path]) | ("try-patch", [base, name, path]) => {
                if op == "patch" {
                    crate::require_dual()?
                }
                if base != &self.latest().version {
                    return Err(stale());
                }
                let (m, f) = name.split_once('.').ok_or_else(crate::usage)?;
                if m == "checks" {
                    return Err(fault("E_FROZEN", "checks are frozen"));
                }
                let mut s = self.latest().sources(&self.base)?;
                let src = s
                    .get_mut(m)
                    .ok_or_else(|| fault("E_MODULE", "unknown module"))?;
                *src = crate::patch::replace(src, f, &read(Path::new(path), MAX_FILE)?)?;
                let fields = self.validate(&s)?;
                if op == "try-patch" {
                    Ok(format!("\"published\":false,{fields}"))
                } else {
                    self.publish(&args[1], "patch", &s, fields)
                }
            }
            ("policy", []) | ("policy", [_]) => self.policy(args.first()),
            ("propose" | "rebaseline", [base, v, dir, file]) => {
                self.rebaseline(op, base, v, dir, file)
            }
            ("propose-lift" | "unrevoke", [base, v, old, module, file]) => {
                self.lift(op, base, v, old, module, file)
            }
            ("log", []) => {
                let rows = self
                    .history
                    .iter()
                    .rev()
                    .map(|r| {
                        format!(
                            "{{\"version\":{},\"action\":{},\"release\":{}}}",
                            quoted(&r.version),
                            quoted(&r.action),
                            quoted(&r.id)
                        )
                    })
                    .collect::<Vec<_>>();
                Ok(format!(
                    "\"head\":{},\"history\":[{}]",
                    quoted(&self.latest().version),
                    rows.join(",")
                ))
            }
            ("show", [n]) | ("show", [n, _]) => {
                let snapshot = if let Some(v) = args.get(1) {
                    self.find(v)?
                } else {
                    self.latest()
                };
                let id = snapshot
                    .files
                    .get(n)
                    .ok_or_else(|| fault("E_MODULE", "module absent in release"))?;
                let source = object(&self.base, id)?;
                Ok(format!(
                    "\"version\":{},\"module\":{},\"sha256\":{},\"source\":{}",
                    quoted(&snapshot.version),
                    quoted(n),
                    quoted(id),
                    quoted(&source)
                ))
            }
            ("export", [v, dest]) => {
                let s = self.find(v)?.sources(&self.base)?;
                let dest = Path::new(dest);
                fs::create_dir(dest).map_err(ioerr)?;
                for (n, src) in &s {
                    write_new(&dest.join(format!("{n}.deep")), src)?
                }
                Ok(format!(
                    "\"exported\":{},\"modules\":{}",
                    quoted(v),
                    s.len()
                ))
            }
            ("revoke", [v, n]) => {
                let d = self
                    .find(v)?
                    .files
                    .get(n)
                    .ok_or_else(|| fault("E_MODULE", "unknown module"))?;
                if self.latest().files.values().any(|x| x == d) {
                    return Err(fault(
                        "E_ACTIVE",
                        "replace the active module before revoking it",
                    ));
                }
                let _guard = lock(&self.base)?;
                if head(&self.base)? != self.latest().id {
                    return Err(stale());
                }
                self.authority.revoke(&self.base, d, v)?;
                Ok(format!("\"revoked\":{}", quoted(d)))
            }
            ("commit" | "try" | "rollback", [base, rest @ ..]) => {
                if op != "try" {
                    crate::require_dual()?;
                }
                if *base != self.latest().version {
                    return Err(stale());
                }
                let mut src = self.latest().sources(&self.base)?;
                let mut action = "commit".to_string();
                if op == "rollback" {
                    if !(2..=3).contains(&rest.len()) {
                        return Err(crate::usage());
                    }
                    let old = self.find(&rest[1])?.sources(&self.base)?;
                    if let Some(name) = rest.get(2) {
                        let (n, func) = name
                            .split_once('.')
                            .map_or((name.as_str(), None), |(m, f)| (m, Some(f)));
                        if n == "checks" {
                            return Err(fault("E_FROZEN", "checks are frozen"));
                        }
                        let old_src = old
                            .get(n)
                            .ok_or_else(|| fault("E_MODULE", "module absent in target"))?;
                        if let Some(f) = func {
                            // Restoring one body keeps current neighbours and contracts. Do
                            // not import a body from a revoked snapshot of this module.
                            self.authority
                                .allowed(&self.base, &hash(old_src.as_bytes()))?;
                            let body = crate::patch::read_body(old_src, f)?;
                            let current = src.get_mut(n).ok_or_else(|| {
                                fault("E_MODULE", "module absent in current version")
                            })?;
                            *current = crate::patch::replace(current, f, body)?;
                        } else {
                            src.insert(n.into(), old_src.clone());
                        }
                        action = format!("restore.{}.{}", rest[1], name);
                        if action.len() > 256 {
                            action = format!("restore.{}.sha256.{}", rest[1], hash(name.as_bytes()))
                        }
                    } else {
                        // The implementation can travel back; the active tests stay pinned.
                        let checks = src.get("checks").ok_or_else(corrupted)?.clone();
                        src = old;
                        src.insert("checks".into(), checks);
                        action = format!("restore.{}", rest[1]);
                    }
                } else {
                    let patches = if op == "try" {
                        rest
                    } else {
                        rest.get(1..).unwrap_or_default()
                    };
                    if patches.is_empty() || patches.len() > MAX_MODULES {
                        return Err(crate::usage());
                    }
                    let mut changed = BTreeSet::new();
                    let mut patch_bytes = 0;
                    for p in patches {
                        let (n, s) = input(Path::new(p))?;
                        if n == "checks" {
                            return Err(fault("E_FROZEN", "checks are frozen"));
                        }
                        if !changed.insert(n.clone()) {
                            return Err(fault("E_MODULE", "duplicate module patch"));
                        }
                        patch_bytes += s.len();
                        if patch_bytes > MAX_INPUT {
                            return Err(fault("E_LIMIT", "sources exceed 512 KiB"));
                        }
                        src.insert(n, s);
                    }
                    if src.values().map(String::len).sum::<usize>() > MAX_INPUT {
                        return Err(fault("E_LIMIT", "sources exceed 512 KiB"));
                    }
                }
                let fields = self.validate(&src)?;
                if op == "try" {
                    Ok(format!("\"published\":false,{fields}"))
                } else {
                    self.publish(&rest[0], &action, &src, fields)
                }
            }
            _ => Err(crate::usage()),
        }
    }
}
