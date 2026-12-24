//! Offline dependency resolution. A lock covers all manifests and module
//! bytes, including the application itself. Dependencies cannot run build code.
use super::*;

fn invalid(message: impl AsRef<str>) -> String {
    fault("E_PACKAGE", message)
}
fn directory(path: &Path) -> Res<()> {
    let meta = fs::symlink_metadata(path).map_err(ioerr)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(invalid("package directory cannot be a reparse point"));
        }
    }
    if !meta.is_dir() {
        return Err(invalid("expected a local package directory"));
    }
    Ok(())
}
fn identity(name: &str, version: &str) -> Res<()> {
    if !module(name)
        || name.len() > 48
        || name.bytes().any(|c| c.is_ascii_uppercase())
        || version.split('.').count() != 3
        || !version
            .split('.')
            .all(|s| s.parse::<u32>().is_ok_and(|n| n.to_string() == s))
    {
        return Err(invalid(
            "expected a lowercase identifier and an exact X.Y.Z version",
        ));
    }
    Ok(())
}

#[derive(Default)]
struct Catalog {
    selected: BTreeMap<String, String>,
    visiting: BTreeSet<String>,
    modules: BTreeSet<String>,
    files: Sources,
    lines: String,
    packages: Vec<String>,
    bytes: usize,
    edges: usize,
}
impl Catalog {
    fn load(&mut self, root: &Path, expected: Option<(&str, &str)>) -> Res<()> {
        let path = if let Some((n, v)) = expected {
            if self.visiting.contains(n) {
                return Err(invalid(format!("dependency cycle at {n}")));
            }
            if let Some(chosen) = self.selected.get(n) {
                if chosen != v {
                    return Err(invalid(format!(
                        "conflicting versions for {n}: {chosen} and {v}"
                    )));
                }
                return Ok(());
            }
            let d = root.join("deps");
            directory(&d)?;
            let d = d.join(n);
            directory(&d)?;
            d.join(v)
        } else {
            root.into()
        };
        directory(&path)?;
        let manifest = read(&path.join("deep.pkg"), 16384)?;
        let mut records = manifest
            .trim_start_matches('\u{feff}')
            .lines()
            .map(|s| s.split('#').next().unwrap_or_default().trim())
            .filter(|s| !s.is_empty())
            .map(|s| s.split_ascii_whitespace().collect::<Vec<_>>());
        let header = records
            .next()
            .ok_or_else(|| invalid("missing package header"))?;
        let ["package", name, version] = header.as_slice() else {
            return Err(invalid("expected package NAME VERSION"));
        };
        let (name, version) = (*name, *version);
        identity(name, version)?;
        if expected.is_some_and(|want| want != (name, version)) {
            return Err(invalid("manifest does not match the required dependency"));
        }
        if self.selected.len() >= 64 || self.visiting.len() >= 24 {
            return Err(fault(
                "E_LIMIT",
                "at most 64 packages and 24 dependency levels",
            ));
        }
        self.selected.insert(name.into(), version.into());
        self.visiting.insert(name.into());
        let mut imports = BTreeMap::new();
        for record in records {
            let ["use", dep, v] = record.as_slice() else {
                return Err(invalid("expected use NAME VERSION"));
            };
            identity(dep, v)?;
            if imports.insert(*dep, *v).is_some() {
                return Err(invalid("duplicate dependency"));
            }
        }
        self.edges += imports.len();
        if self.edges > 512 {
            return Err(fault("E_LIMIT", "at most 512 dependency declarations"));
        }
        for (&dep, &v) in &imports {
            self.load(root, Some((dep, v)))?;
        }
        self.visiting.remove(name);
        self.lines += &format!("package {name} {version} {}\n", hash(manifest.as_bytes()));
        let src = path.join("src");
        directory(&src)?;
        let mut modules = BTreeMap::new();
        for file in fs::read_dir(&src).map_err(ioerr)? {
            let path = file.map_err(ioerr)?.path();
            if path.extension().is_none_or(|x| x != "deep") {
                continue;
            }
            let (m, text) = input(&path)?;
            if !module(&m)
                || (expected.is_some() && matches!(m.as_str(), "app" | "checks"))
                || !self.modules.insert(m.to_ascii_lowercase())
            {
                return Err(invalid(format!(
                    "reserved, invalid or duplicate module {m}"
                )));
            }
            self.bytes += text.len();
            if self.bytes > MAX_INPUT || self.modules.len() > MAX_MODULES {
                return Err(fault(
                    "E_LIMIT",
                    "resolved project exceeds module or source limit",
                ));
            }
            modules.insert(m, text);
        }
        if modules.is_empty() {
            return Err(invalid(format!("no src/*.deep modules in {name}")));
        }
        for (m, text) in modules {
            self.lines += &format!("module {m} {}\n", hash(text.as_bytes()));
            self.files.insert(m, text);
        }
        let uses = imports
            .iter()
            .map(|(k, v)| format!("{k}@{v}"))
            .collect::<Vec<_>>();
        self.packages.push(format!(
            r#"{{"package":{},"version":{},"uses":{}}}"#,
            quoted(name),
            quoted(version),
            list(&uses)
        ));
        Ok(())
    }
}

pub(crate) fn package(args: &[String]) -> Res<String> {
    let [op, dir, rest @ ..] = args else {
        return Err(crate::usage());
    };
    match (op.as_str(), rest) {
        ("lock" | "check" | "tree", []) | ("build", [_, _]) => {}
        ("build", [_, _, flag, _]) if flag == "--owner" => {}
        _ => return Err(crate::usage()),
    }
    let root = Path::new(dir);
    let mut graph = Catalog::default();
    graph.load(root, None)?;
    if !graph.files.contains_key("app") || !graph.files.contains_key("checks") {
        return Err(invalid("root package needs app.deep and checks.deep"));
    }
    let lockfile = root.join("deep.lock");
    let bytes = format!("deep-lock-v1\n{}", graph.lines);
    let summary = format!(
        r#""packages":{},"modules":{},"dependencies":{},"lock_sha256":{}"#,
        graph.selected.len(),
        graph.files.len(),
        graph.edges,
        quoted(&hash(bytes.as_bytes()))
    );
    if op == "tree" {
        return Ok(format!(
            r#"{summary},"resolved":[{}]"#,
            graph.packages.join(",")
        ));
    }
    if op == "lock" {
        if lockfile.try_exists().map_err(ioerr)?
            && !read(&lockfile, MAX_FILE)?.starts_with("deep-lock-v1\n")
        {
            return Err(fault(
                "E_LOCKFILE",
                "refuse to replace an unrelated deep.lock",
            ));
        }
        let tmp = root.join(format!(".deep-lock-{}.tmp", std::process::id()));
        write_new(&tmp, &bytes)?;
        if let Err(e) = fs::rename(&tmp, &lockfile) {
            let _ = fs::remove_file(&tmp);
            return Err(ioerr(e));
        }
        return Ok(summary);
    }
    if read(&lockfile, MAX_FILE).as_deref() != Ok(bytes.as_str()) {
        return Err(fault(
            "E_LOCKFILE",
            "deep.lock missing or changed sources, inspect pkg tree and update with pkg lock",
        ));
    }
    if op == "check" {
        return Ok(summary);
    }
    crate::require_dual()?;
    let out = Path::new(&rest[0]);
    if out.try_exists().map_err(ioerr)? {
        return Err(fault(
            "E_EXISTS",
            "pkg build expects a new output directory",
        ));
    }
    if !label(&rest[1]) {
        return Err(fault("E_LABEL", "invalid initial version"));
    }
    let key = rest.get(3).map(Path::new);
    // Consume the bytes already checked against the lock. Reopening the
    // vendor tree here could compile a different version during an edit.
    fs::create_dir(out).map_err(ioerr)?;
    for (m, source) in &graph.files {
        write_new(&out.join(format!("{m}.deep")), source)?;
    }
    write_new(&out.join("deep.lock"), &bytes)?;
    let release = Repo::init_with(out, &rest[1], key, &std::env::current_exe().map_err(ioerr)?)?;
    Ok(format!(r#"{summary},{release}"#))
}
