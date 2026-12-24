//! Host capabilities are paths chosen by the caller. Guest functions receive
//! only bounded UTF-8 values. Each job pins one accepted release until commit.
use super::*;
use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, BufWriter},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
};

fn cancelled(stop: &AtomicBool) -> Res<()> {
    if stop.load(Ordering::Acquire) {
        return Err(fault(
            "E_CANCELLED",
            "task was cancelled before publication",
        ));
    }
    Ok(())
}

// Never truncate an existing destination, including one created by a competing
// process after validation. Both paths have the same parent directory.
// MoveFileW never replaces an existing destination. Unlike creating a hard
// link, a same-directory rename also works in a restricted Windows account.
#[cfg(windows)]
fn publish_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileW(existing: *const u16, new_name: *const u16) -> i32;
    }
    let wide = |s: &Path| -> std::io::Result<Vec<u16>> {
        let mut v: Vec<_> = std::path::absolute(s)?.as_os_str().encode_wide().collect();
        if v.contains(&0) {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        v.push(0);
        Ok(v)
    };
    let src = wide(from)?;
    let dst = wide(to)?;
    // SAFETY: both buffers are NUL-terminated and outlive this synchronous call.
    if unsafe { MoveFileW(src.as_ptr(), dst.as_ptr()) } == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}
#[cfg(not(windows))]
fn publish_new(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::hard_link(from, to)
}
struct Pending(PathBuf);
impl Pending {
    fn create(output: &Path) -> Res<(Self, File)> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        if output.try_exists().map_err(ioerr)? {
            return Err(fault("E_EXISTS", "task output must be a new file"));
        }
        let base = output.parent().ok_or_else(crate::usage)?;
        for _ in 0..32 {
            let path = base.join(format!(
                ".deep-task-{}-{}.tmp",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            if path == output {
                continue;
            }
            match File::create_new(&path) {
                Ok(file) => return Ok((Self(path), file)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(ioerr(e)),
            }
        }
        Err(fault("E_BUSY", "no free task spool name"))
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.0);
        }
    }
}

fn chunk(reader: &mut BufReader<File>, start: usize) -> Res<Vec<String>> {
    let mut rows = Vec::with_capacity(32);
    for i in 0..32 {
        let mut raw = String::new();
        if reader
            .by_ref()
            .take(4099)
            .read_line(&mut raw)
            .map_err(ioerr)?
            == 0
        {
            break;
        }
        if raw.ends_with('\n') {
            raw.pop();
            if raw.ends_with('\r') {
                raw.pop();
            }
        }
        if raw.len() > 4096 {
            return Err(fault(
                "E_LIMIT",
                format!("input row {} exceeds 4096 UTF-8 bytes", start + i),
            ));
        }
        rows.push(raw);
    }
    Ok(rows)
}

fn annotate(start: usize, e: String) -> String {
    let row = e
        .strip_prefix(r#"{"batch_row":"#)
        .and_then(|s| s.split_once(','))
        .and_then(|(n, _)| n.parse::<usize>().ok())
        .unwrap_or(1);
    match e.strip_prefix('{') {
        Some(tail) => format!(r#"{{"row":{},{}"#, start + row.saturating_sub(1), tail),
        None => e,
    }
}

// A fixed pool with at most two blocks in flight per worker. Completed results
// must reach the file in input order regardless of which process returns first.
fn parallel(
    pool: Vec<Worker>,
    name: &str,
    reader: &mut BufReader<File>,
    out: &mut impl Write,
    stop: &AtomicBool,
) -> Res<usize> {
    type Job = (Vec<String>, mpsc::SyncSender<Res<String>>);
    std::thread::scope(|scope| {
        let mut queue = Vec::new();
        for mut w in pool {
            let (send, rx) = mpsc::sync_channel::<Job>(1);
            queue.push(send);
            scope.spawn(move || {
                while let Ok((lines, reply)) = rx.recv() {
                    if reply.send(w.rows(name, None, &lines)).is_err() {
                        break;
                    }
                }
            });
        }
        let mut waiting = VecDeque::new();
        let (mut rows, mut batch, mut done) = (0, 0, false);
        let lost = || fault("E_WORKER", "task channel closed");
        loop {
            cancelled(stop)?;
            if !done && waiting.len() < queue.len() * 2 {
                let lines = chunk(reader, rows + 1)?;
                if lines.is_empty() {
                    done = true;
                    continue;
                }
                let (send, rx) = mpsc::sync_channel(1);
                let n = lines.len();
                queue[batch % queue.len()]
                    .send((lines, send))
                    .map_err(|_| lost())?;
                waiting.push_back((rows + 1, rx));
                rows += n;
                batch += 1;
            } else if let Some((start, rx)) = waiting.pop_front() {
                let body = rx
                    .recv()
                    .map_err(|_| lost())?
                    .map_err(|e| annotate(start, e))?;
                out.write_all(body.as_bytes()).map_err(ioerr)?;
            } else {
                break;
            }
        }
        Ok(rows)
    })
}

impl Repo {
    pub(crate) fn file_task(&self, op: &str, args: &[String], stop: &AtomicBool) -> Res<String> {
        crate::require_dual()?;
        let version = args.first().ok_or_else(crate::usage)?;
        let release = self.find(version)?;
        let source = release.sources(&self.base)?;
        let baseline = self.history[release.baseline].sources(&self.base)?;
        self.check_sources(&source)?;
        let id = release
            .evidence
            .as_ref()
            .ok_or_else(|| fault("E_POLICY", "missing acceptance record"))?;
        let record = sized_object(&self.base, id, 4 * 1024 * 1024 + 65)?;
        let source_key = source_id(&release.files);
        let exe = &self.worker_path;
        let open = || -> Res<Worker> {
            let mut w = Worker::at(exe)?;
            let verified = crate::with_format(true, || {
                w.ask(b'P', &baseline)?;
                w.validate(&source)
            })?;
            if record != format!("{source_key}\n{}", verified.evidence) {
                return Err(fault(
                    "E_INTEGRITY",
                    "task release differs from its verification record",
                ));
            }
            Ok(w)
        };
        run_file_task(
            op,
            args,
            stop,
            &self.base,
            &self.latest().id,
            &release.id,
            open,
            || {
                if release.sources(&self.base)? != source
                    || sized_object(&self.base, id, 4 * 1024 * 1024 + 65)? != record
                {
                    return Err(corrupted());
                }
                self.check_sources(&source)?;
                Ok(())
            },
        )
    }
}
pub(super) fn run_file_task(
    op: &str,
    args: &[String],
    stop: &AtomicBool,
    base: &Path,
    pinned: &str,
    release: &str,
    prepare: impl Fn() -> Res<Worker> + Sync,
    final_check: impl FnOnce() -> Res<()>,
) -> Res<String> {
    crate::require_dual()?;
    let [version, name, input, output, extra @ ..] = args else {
        return Err(crate::usage());
    };
    let fold = op == "fold";
    if extra.len() > 1 || !matches!(op, "task" | "fold") {
        return Err(crate::usage());
    }
    let mut state = if fold && !extra.is_empty() {
        read(Path::new(&extra[0]), 4096)?
    } else {
        String::new()
    };
    let jobs = if fold {
        1
    } else if let Some(n) = extra.first() {
        n.parse::<usize>()
            .ok()
            .filter(|n| (1..=8).contains(n))
            .ok_or_else(crate::usage)?
    } else {
        std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(4)
    };
    let input = Path::new(input);
    let output = Path::new(output);
    if !fs::symlink_metadata(input).map_err(ioerr)?.is_file() {
        return Err(fault("E_IO", "task input must be a regular file"));
    }
    let mut reader = BufReader::new(File::open(input).map_err(ioerr)?);
    let (spool, file) = Pending::create(output)?;
    let mut writer = BufWriter::new(file);
    let check = || {
        cancelled(stop)?;
        if head(base)? != pinned {
            return Err(stale());
        }
        Ok(())
    };
    check()?;
    let open = || -> Res<Worker> {
        let mut w = prepare()?;
        // Check the signature even for an empty file.
        w.rows(name, fold.then_some(""), &[])?;
        Ok(w)
    };
    let mut pool = std::thread::scope(|scope| {
        let starts = (0..jobs).map(|_| scope.spawn(open)).collect::<Vec<_>>();
        starts
            .into_iter()
            .map(|job| {
                job.join()
                    .map_err(|_| fault("E_WORKER", "task worker failed"))?
            })
            .collect::<Res<Vec<_>>>()
    })?;
    let rows = if fold {
        let mut total = 0;
        loop {
            check()?;
            let lines = chunk(&mut reader, total + 1)?;
            if lines.is_empty() {
                break;
            }
            state = pool[0]
                .rows(name, Some(&state), &lines)
                .map_err(|e| annotate(total + 1, e))?;
            total += lines.len();
        }
        writer.write_all(state.as_bytes()).map_err(ioerr)?;
        total
    } else {
        parallel(pool, name, &mut reader, &mut writer, stop)?
    };
    writer.flush().map_err(ioerr)?;
    writer.get_ref().sync_all().map_err(ioerr)?;
    let bytes = writer.get_ref().metadata().map_err(ioerr)?.len();
    drop(writer);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let _guard = loop {
        check()?;
        match lock(base) {
            Err(e) if e.contains("\"E_BUSY\"") && std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(4))
            }
            other => break other?,
        }
    };
    check()?;
    final_check()?;
    cancelled(stop)?;
    publish_new(&spool.0, output).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            fault("E_EXISTS", "task output already exists")
        } else {
            ioerr(e)
        }
    })?;
    #[cfg(windows)]
    {
        let mut moved = spool;
        moved.0.clear();
    }
    Ok(format!(
        r#""operation":{},"version":{},"release":{},"entry":{},"backend":"verify","workers":{jobs},"rows":{rows},"bytes":{bytes},"evidence_match":true"#,
        quoted(op),
        quoted(version),
        quoted(release),
        quoted(name)
    ))
}
