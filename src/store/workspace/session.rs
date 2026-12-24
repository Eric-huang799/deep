//! Workspace sessions retain compiled code, never acceptance decisions.
//! Every command reopens the published HEAD and pins the same project identity.
use super::*;
use std::io::{self, BufRead};
#[derive(Default)]
pub(super) struct Session {
    pub live: bool,
    pub disk: Option<bool>,
    identity: Option<String>,
    pub(super) latest: Option<(String, Snapshot)>,
    workers: std::collections::VecDeque<(String, Worker)>,
}
impl Session {
    pub fn open(&self, base: &Path) -> Res<Project> {
        let repo = Project::open(base.into(), false)?;
        self.check(&repo)?;
        Ok(repo)
    }
    pub fn check(&self, repo: &Project) -> Res<()> {
        if let Some(id) = &self.identity {
            if &repo.chain.raw[0].0 != id {
                return Err(fault("E_OWNER", "workspace identity changed"));
            }
        }
        Ok(())
    }
    pub fn use_disk(&self, repo: &Project) -> bool {
        // On the large settlement workload, decrypting every package took
        // longer than a cold rebuild. Expose both policies for measurements.
        self.disk
            .unwrap_or(!self.live && repo.graph.order.len() < 32)
    }
    pub fn fresh(&self, repo: &Project, read_cache: bool) -> Res<Worker> {
        let mut w = Worker::new()?;
        if read_cache && self.use_disk(repo) {
            w.enable_bundle(&repo.base.join("cache"));
        }
        Ok(w)
    }
    pub fn worker(&mut self, repo: &Project, p: &str) -> Res<Worker> {
        if let Some(i) = self.workers.iter().position(|(key, _)| key == p) {
            return Ok(self.workers.remove(i).unwrap().1);
        }
        if self.workers.len() >= 6 {
            return Ok(self.workers.pop_front().unwrap().1);
        }
        self.fresh(repo, true)
    }
    pub fn retain(&mut self, p: &str, w: Worker) {
        self.workers.push_back((p.to_owned(), w))
    }
    pub fn clear(&mut self) {
        self.workers.clear()
    }
}

pub(super) fn serve(path: &str, base: &Path, disk: Option<bool>) -> Res<String> {
    let first = Project::open(base.to_owned(), false)?;
    let mut session = Session {
        live: true,
        disk,
        identity: Some(first.chain.raw[0].0.clone()),
        ..Session::default()
    };
    drop(first);
    let mut stdin = io::stdin().lock();
    loop {
        let mut line = String::new();
        let n = stdin
            .by_ref()
            .take(65537)
            .read_line(&mut line)
            .map_err(ioerr)?;
        if n > 65536 {
            return Err(fault("E_LIMIT", "session line exceeds 64 KiB"));
        }
        if n == 0 || line.trim() == "quit" {
            return Ok(r#""session":"closed""#.into());
        }
        if line.trim().is_empty() {
            continue;
        }
        let start = Instant::now();
        let mut style = crate::compact();
        let mut projects = crate::selected();
        let result = crate::words(line.trim()).and_then(|mut parts| {
            loop {
                match parts.first().map(String::as_str) {
                    Some("--compact") => {
                        style = true;
                        parts.remove(0);
                    }
                    Some("--full") => {
                        style = false;
                        parts.remove(0);
                    }
                    // A session can project outputs per line, so one warm
                    // process serves many narrow Agent calls.
                    Some("--select") => {
                        let value = parts.get(1).ok_or_else(usage)?;
                        projects = Some(crate::selection(value).ok_or_else(usage)?);
                        parts.drain(..2);
                    }
                    _ => break,
                }
            }
            let (op, rest) = parts.split_first().ok_or_else(usage)?;
            if matches!(op.as_str(), "init" | "serve") {
                return Err(usage());
            }
            crate::with_selection(projects, || {
                crate::with_format(style, || dispatch(&mut session, op, path, rest))
            })
        });
        crate::with_format(style, || crate::show(result, start));
    }
}
