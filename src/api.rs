//! A host-side library. Publication uses the same lock, history and isolated
//! worker as the CLI; the host never needs to parse command lines or start a shell.
use crate::{fault, ioerr, store::Repo, with_format};
use std::path::{Path, PathBuf};

/// Full single-line JSON. Success and failure are distinguished by Result and by ok.
pub type Reply = Result<String, String>;

/// One warm session. Use a trusted, version-matched Deep executable for the worker.
/// Make a separate session per writer. Reload after another writer advances HEAD.
pub struct Repository {
    repo: Repo,
    root: PathBuf,
    worker: PathBuf,
    compact: bool,
    pinned: String,
}

fn paths(dir: &Path, worker: &Path) -> Result<(PathBuf, PathBuf), String> {
    let exe = worker.canonicalize().map_err(ioerr)?;
    if !exe.is_file() {
        return Err(fault("E_IO", "expected a trusted Deep executable"));
    }
    Ok((dir.canonicalize().map_err(ioerr)?, exe))
}
fn path(p: &Path) -> Result<&str, String> {
    p.to_str()
        .ok_or_else(|| fault("E_IO", "path is not valid Unicode"))
}
impl Repository {
    /// Initialize a source directory with an optional public key file.
    pub fn init(
        dir: &Path,
        worker: &Path,
        version: &str,
        owner: Option<&Path>,
    ) -> Result<Self, String> {
        let (root, exe) = paths(dir, worker)?;
        Repo::init_with(&root, version, owner, &exe)?;
        Self::open(&root, &exe)
    }
    pub fn open(dir: &Path, worker: &Path) -> Result<Self, String> {
        let (root, worker) = paths(dir, worker)?;
        let repo = Repo::open_with(&root, &worker)?;
        let pinned = repo.project_id().to_owned();
        Ok(Self {
            repo,
            root,
            worker,
            pinned,
            compact: false,
        })
    }
    /// Require the root identity previously recorded by a trusted host.
    pub fn open_pinned(dir: &Path, worker: &Path, project_id: &str) -> Result<Self, String> {
        let session = Self::open(dir, worker)?;
        if session.pinned != project_id {
            return Err(fault("E_OWNER", "project identity mismatch"));
        }
        Ok(session)
    }
    pub fn project_id(&self) -> &str {
        &self.pinned
    }
    pub fn version(&self) -> &str {
        self.repo.version()
    }
    pub fn compact(&mut self, on: bool) {
        self.compact = on;
    }
    pub fn reload(&mut self) -> Result<(), String> {
        let session = Self::open_pinned(&self.root, &self.worker, &self.pinned)?;
        self.repo = session.repo;
        Ok(())
    }
    fn request(&mut self, op: &str, args: &[&str]) -> Reply {
        let a: Vec<_> = args.iter().map(|s| s.to_string()).collect();
        with_format(self.compact, || self.repo.command(op, &a))
            .map(|fields| format!(r#"{{"ok":true,{fields}}}"#))
    }
    pub fn run(&mut self, version: Option<&str>) -> Reply {
        self.request("run", version.as_slice())
    }
    /// Inspect a release's original acceptance record, without re-executing it.
    pub fn evidence(&mut self, version: Option<&str>) -> Reply {
        self.request("evidence", version.as_slice())
    }
    /// Re-evaluate a snapshot and compare every deterministic evidence field.
    pub fn audit(&mut self, version: Option<&str>) -> Reply {
        self.request("audit", version.as_slice())
    }
    /// Conservative reverse closure, including the function itself.
    pub fn impact(&mut self, function: &str, version: Option<&str>) -> Reply {
        if let Some(v) = version {
            self.request("impact", &[function, v])
        } else {
            self.request("impact", &[function])
        }
    }
    /// Use a committed snapshot and pass values as data, without a shell.
    pub fn invoke(&mut self, version: &str, function: &str, values: &[&str]) -> Reply {
        let mut args = vec![version, function];
        args.extend_from_slice(values);
        self.request("invoke", &args)
    }
    pub fn prove(&mut self, function: &str, version: Option<&str>) -> Reply {
        if let Some(v) = version {
            self.request("prove", &[function, v])
        } else {
            self.request("prove", &[function])
        }
    }
    pub fn context(&mut self, function: &str, version: Option<&str>) -> Reply {
        if let Some(v) = version {
            self.request("context", &[function, v])
        } else {
            self.request("context", &[function])
        }
    }
    pub fn probe(&mut self, function: &str, ranges: &[(i64, i64)]) -> Reply {
        if !(1..=2).contains(&ranges.len()) {
            return Err(crate::usage());
        }
        let bounds: Vec<_> = ranges
            .iter()
            .flat_map(|(l, h)| [l.to_string(), h.to_string()])
            .collect();
        let mut args = vec![function];
        args.extend(bounds.iter().map(String::as_str));
        self.request("probe", &args)
    }
    pub fn policy(&mut self) -> Reply {
        self.request("policy", &[])
    }
    pub fn log(&mut self) -> Reply {
        self.request("log", &[])
    }
    pub fn show(&mut self, module: &str) -> Reply {
        self.request("show", &[module])
    }
    pub fn body(&mut self, function: &str) -> Reply {
        self.request("body", &[function])
    }
    pub fn preview(&mut self, base: &str, modules: &[&Path]) -> Reply {
        let mut args = vec![base];
        for file in modules {
            args.push(path(file)?)
        }
        self.request("try", &args)
    }
    pub fn commit(&mut self, base: &str, new: &str, modules: &[&Path]) -> Reply {
        let mut args = vec![base, new];
        for file in modules {
            args.push(path(file)?)
        }
        self.request("commit", &args)
    }
    pub fn preview_patch(&mut self, base: &str, function: &str, body: &Path) -> Reply {
        self.request("try-patch", &[base, function, path(body)?])
    }
    pub fn patch(&mut self, base: &str, new: &str, function: &str, body: &Path) -> Reply {
        self.request("patch", &[base, new, function, path(body)?])
    }
    /// Reapply one unchanged function's edit against a newer release, with full validation.
    pub fn merge(&mut self, base: &str, new: &str, function: &str, body: &Path) -> Reply {
        self.request("merge", &[base, new, function, path(body)?])
    }
    pub fn rollback(&mut self, base: &str, new: &str, old: &str, module: Option<&str>) -> Reply {
        if let Some(m) = module {
            self.request("rollback", &[base, new, old, m])
        } else {
            self.request("rollback", &[base, new, old])
        }
    }
    pub fn export(&mut self, version: &str, dir: &Path) -> Reply {
        self.request("export", &[version, path(dir)?])
    }
    pub fn propose(&mut self, base: &str, new: &str, snapshot: &Path, output: &Path) -> Reply {
        self.request("propose", &[base, new, path(snapshot)?, path(output)?])
    }
    pub fn rebaseline(
        &mut self,
        base: &str,
        new: &str,
        snapshot: &Path,
        signature: &Path,
    ) -> Reply {
        self.request(
            "rebaseline",
            &[base, new, path(snapshot)?, path(signature)?],
        )
    }
    pub fn revoke(&mut self, version: &str, module: &str) -> Reply {
        self.request("revoke", &[version, module])
    }
    pub fn propose_lift(
        &mut self,
        base: &str,
        new: &str,
        old: &str,
        module: &str,
        output: &Path,
    ) -> Reply {
        self.request("propose-lift", &[base, new, old, module, path(output)?])
    }
    pub fn unrevoke(
        &mut self,
        base: &str,
        new: &str,
        old: &str,
        module: &str,
        signature: &Path,
    ) -> Reply {
        self.request("unrevoke", &[base, new, old, module, path(signature)?])
    }
}

/// A host-side file job. The caller owns the handle. Cancellation is
/// cooperative: a completed publication cannot be undone by cancel().
pub struct Job {
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    join: std::thread::JoinHandle<Reply>,
}
impl Job {
    pub fn cancel(&self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Release);
    }
    pub fn is_finished(&self) -> bool {
        self.join.is_finished()
    }
    pub fn wait(self) -> Reply {
        self.join
            .join()
            .map_err(|_| fault("E_WORKER", "task thread failed"))?
    }
}

impl Repository {
    /// Run independent Text rows in order, writing one JSON value per line.
    pub fn spawn_task(
        &self,
        version: &str,
        function: &str,
        input: &Path,
        output: &Path,
        jobs: usize,
    ) -> Result<Job, String> {
        self.launch(
            "task",
            version,
            function,
            input,
            output,
            Some(jobs.to_string()),
        )
    }
    /// Reduce ordered Text rows to a restartable UTF-8 state file.
    pub fn spawn_fold(
        &self,
        version: &str,
        function: &str,
        input: &Path,
        output: &Path,
        previous: Option<&Path>,
    ) -> Result<Job, String> {
        self.launch(
            "fold",
            version,
            function,
            input,
            output,
            previous.map(path).transpose()?.map(str::to_owned),
        )
    }
    fn launch(
        &self,
        op: &'static str,
        version: &str,
        function: &str,
        input: &Path,
        output: &Path,
        option: Option<String>,
    ) -> Result<Job, String> {
        let mut args = vec![
            version.to_string(),
            function.to_string(),
            path(input)?.to_owned(),
            path(output)?.to_owned(),
        ];
        args.extend(option);
        let root = self.root.clone();
        let exe = self.worker.clone();
        let project = self.pinned.clone();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = cancel.clone();
        let join = std::thread::Builder::new()
            .name("deep-file-task".into())
            .spawn(move || {
                let repo = Self::open_pinned(&root, &exe, &project)?;
                repo.repo
                    .file_task(op, &args, &stop)
                    .map(|fields| format!(r#"{{"ok":true,{fields}}}"#))
            })
            .map_err(ioerr)?;
        Ok(Job { cancel, join })
    }
}
