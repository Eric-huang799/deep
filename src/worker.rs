//! The interpreter runs in a child process. Frames carry bounded sources and
//! optional bytecode, never paths, keys, native pointers or executable objects.
#[path = "cache.rs"]
mod cache;
use crate::bytecode::cache::LIMIT as CACHE_LIMIT;
use crate::{
    diagnostic, engine::Engine, fault, ioerr, Res, Sources, MAX_FILE, MAX_INPUT, MAX_MODULES,
};
use std::{
    env,
    io::{self, Read, Write},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid worker frame")
}
fn read_bytes(r: &mut impl Read, limit: usize) -> io::Result<Vec<u8>> {
    let mut len = [0; 4];
    r.read_exact(&mut len)?;
    let n = u32::from_le_bytes(len) as usize;
    if n > limit {
        return Err(bad());
    }
    let mut bytes = vec![0; n];
    r.read_exact(&mut bytes)?;
    Ok(bytes)
}
fn get(r: &mut impl Read, limit: usize) -> io::Result<String> {
    String::from_utf8(read_bytes(r, limit)?).map_err(|_| bad())
}
fn write_bytes(w: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    w.write_all(&(bytes.len() as u32).to_le_bytes())?;
    w.write_all(bytes)
}
fn put(w: &mut impl Write, s: &str) -> io::Result<()> {
    write_bytes(w, s.as_bytes())
}

pub fn child_loop() -> io::Result<()> {
    let (mut r, mut w) = (io::stdin().lock(), io::stdout().lock());
    let mut hello = [0; 3];
    r.read_exact(&mut hello)?;
    if hello[0] != 7 {
        return Err(bad());
    }

    let backend = match hello[1] {
        0 => crate::engine::Backend::Vm,
        1 => crate::engine::Backend::Native,
        2 => crate::engine::Backend::Verify,
        _ => return Err(bad()),
    };
    let info = crate::sandbox::restrict_self().and_then(|_| crate::sandbox::report());
    match info {
        Err(e) => {
            put(&mut w, &format!("-{e}"))?;
            w.flush()?;
            return Err(e);
        }
        Ok(v) => {
            put(&mut w, &format!("+{v}"))?;
            w.flush()?
        }
    }
    let mut engine = Engine::new(backend);
    let mut pinned_sources: Option<Sources> = None;
    let mut ready = false;
    loop {
        let mut header = [0; 2];
        if let Err(e) = r.read_exact(&mut header) {
            if e.kind() == io::ErrorKind::UnexpectedEof {
                return Ok(());
            }
            return Err(e);
        }
        let [flags, count] = header;
        crate::COMPACT.set(flags & 128 != 0);
        // A batch can run only immediately after complete dual validation
        // of this exact image. Files, locks and output handles stay outside.
        if flags & 127 == b'L' {
            if !ready || count > 32 {
                return Err(bad());
            }
            let mut operation = [0];
            r.read_exact(&mut operation)?;
            let state = match operation[0] {
                0 => None,
                1 => Some(get(&mut r, 4096)?),
                _ => return Err(bad()),
            };
            let name = get(&mut r, 257)?;
            let rows = (0..count)
                .map(|_| get(&mut r, 4096))
                .collect::<io::Result<Vec<_>>>()?;
            let msg = match engine.rows(&name, state, &rows) {
                Ok(answer) => format!("+{answer}"),
                Err((row, e)) => format!(r#"-{{"batch_row":{row},{}"#, &diagnostic(e)[1..]),
            };
            put(&mut w, &msg)?;
            w.flush()?;
            continue;
        }
        let same = flags & 127 == b'H';
        let caching = same || flags & 127 == b'K';
        let fresh = flags & 127 == b'B';
        let mode = if caching || fresh { b'V' } else { flags & 127 };
        if !matches!(
            mode,
            b'P' | b'V' | b'R' | b'C' | b'A' | b'I' | b'Q' | b'X' | b'F' | b'T' | b'U'
        ) || count == 0
            || count as usize > MAX_MODULES
        {
            return Err(bad());
        }
        let files = if same {
            let saved = pinned_sources.take().ok_or_else(bad)?;
            if saved.len() != count as usize {
                return Err(bad());
            }
            saved
        } else {
            let mut files = Sources::new();
            let mut total = 0;
            for _ in 0..count {
                let name = get(&mut r, 128)?;
                let src = get(&mut r, MAX_FILE)?;
                total += src.len();
                if total > MAX_INPUT || files.insert(name, src).is_some() {
                    return Err(bad());
                }
            }
            files
        };
        if caching {
            let mut remaining = CACHE_LIMIT;
            let mut inputs = std::collections::BTreeMap::new();
            for module in files.keys() {
                let mut base = [0];
                r.read_exact(&mut base)?;
                let bytes = read_bytes(&mut r, remaining)?;
                remaining -= bytes.len();
                if !bytes.is_empty() {
                    inputs.insert(module.clone(), (base[0] == 1, bytes));
                }
            }
            engine.cache_input = Some(inputs);
        }
        let mut args = vec![];
        if matches!(mode, b'A' | b'I' | b'Q' | b'X' | b'F' | b'T' | b'U' | b'V') {
            let mut n = [0];
            r.read_exact(&mut n)?;
            if (n[0] == 0 && mode != b'V') || (mode == b'V' && n[0] > 16) {
                return Err(bad());
            }
            for _ in 0..n[0] {
                args.push(get(
                    &mut r,
                    if matches!(mode, b'A' | b'U') {
                        4101
                    } else {
                        257
                    },
                )?)
            }
        }
        let msg = match engine.evaluate(if fresh { b'B' } else { mode }, &files, &args) {
            Ok(fields) if mode == b'V' => {
                format!("+{fields}\0{}\0{}", engine.evidence, engine.wire)
            }
            Ok(fields) => format!("+{fields}"),
            Err(e) => format!("-{}", diagnostic(e)),
        };
        ready = mode == b'V' && backend == crate::engine::Backend::Verify && msg.starts_with('+');
        if mode == b'P' && msg.starts_with('+') {
            pinned_sources = Some(files.clone());
        }
        put(&mut w, &msg)?;
        if mode == b'V' {
            w.write_all(&(engine.cache_stats.0 as u32).to_le_bytes())?;
            w.write_all(&(engine.cache_stats.1 as u32).to_le_bytes())?;
            if caching {
                for module in files.keys() {
                    let bytes = engine.cache_output.remove(module).unwrap_or_default();
                    write_bytes(&mut w, &bytes)?;
                }
            }
        }
        w.flush()?;
    }
}

#[derive(Default)]
struct CacheReply {
    stats: (usize, usize),
    modules: Vec<Vec<u8>>,
}
fn read_reply(r: &mut impl Read, frame: &[u8]) -> io::Result<(String, CacheReply)> {
    let msg = get(r, 6 << 20)?;
    let mut reply = CacheReply::default();
    let mode = frame[0] & 127;
    if matches!(mode, b'H' | b'K' | b'V' | b'B') {
        let mut number = [0; 4];
        r.read_exact(&mut number)?;
        let hits = u32::from_le_bytes(number) as usize;
        r.read_exact(&mut number)?;
        reply.stats = (hits, u32::from_le_bytes(number) as usize);
        if matches!(mode, b'H' | b'K') {
            let mut remaining = CACHE_LIMIT;
            for _ in 0..frame[1] {
                let bytes = read_bytes(r, remaining)?;
                remaining -= bytes.len();
                reply.modules.push(bytes);
            }
        }
    }
    Ok((msg, reply))
}

pub struct Verdict {
    pub wire: String,
    pub fields: String,
    pub evidence: String,
}
impl std::fmt::Display for Verdict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.fields)
    }
}
pub struct Worker {
    process: Child,
    _guard: crate::sandbox::Guard,
    pub info: String,
    tx: mpsc::Sender<Vec<u8>>,
    rx: mpsc::Receiver<io::Result<(String, CacheReply)>>,
    cache_dir: Option<std::path::PathBuf>,
    bundle: bool,
    prefetched: Option<cache::Batch>,
    pinned: Sources,
    resident: Sources,
    cache_stats: (usize, usize),
    reply: CacheReply,
    poisoned: bool,
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}
impl Worker {
    pub fn new() -> Res<Self> {
        Self::at(&env::current_exe().map_err(ioerr)?)
    }
    pub fn at(path: &std::path::Path) -> Res<Self> {
        let mut process = Command::new(path)
            .arg("__worker")
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(ioerr)?;
        let guard = match crate::sandbox::attach(&process) {
            Ok(g) => g,
            Err(e) => {
                let _ = process.kill();
                let _ = process.wait();
                return Err(fault("E_SANDBOX", e.to_string()));
            }
        };
        let mut w = process.stdin.take().unwrap();
        let mut r = process.stdout.take().unwrap();
        let (tx, requests) = mpsc::channel::<Vec<u8>>();
        let (replies, rx) = mpsc::channel();
        thread::spawn(move || {
            for frame in requests {
                let result = w
                    .write_all(&frame)
                    .and_then(|_| w.flush())
                    .and_then(|_| read_reply(&mut r, &frame));
                let stop = result.is_err();
                if replies.send(result).is_err() || stop {
                    break;
                }
            }
        });
        let mut worker = Self {
            process,
            _guard: guard,
            info: String::new(),
            tx,
            rx,
            poisoned: false,
            cache_dir: None,
            bundle: false,
            prefetched: None,
            pinned: Sources::new(),
            resident: Sources::new(),
            cache_stats: (0, 0),
            reply: CacheReply::default(),
        };
        let backend = crate::BACKEND.get().copied().unwrap_or_default();
        worker.info = worker
            .exchange(vec![7, backend as u8, 0], None)
            .map_err(|e| fault("E_SANDBOX", e))?;
        Ok(worker)
    }
    pub fn usable(&self) -> bool {
        !self.poisoned
    }
    pub fn enable_cache(&mut self, dir: &std::path::Path) {
        self.resident.clear();
        self.bundle = false;
        self.prefetched = None;
        self.cache_dir = std::fs::create_dir_all(dir).ok().map(|_| dir.to_path_buf());
    }
    pub fn enable_bundle(&mut self, dir: &std::path::Path) {
        self.enable_cache(dir);
        self.bundle = true;
    }
    pub fn take_cache_stats(&mut self) -> (usize, usize) {
        std::mem::take(&mut self.cache_stats)
    }
    pub fn validate(&mut self, files: &Sources) -> Res<Verdict> {
        self.validate_outputs(files, &[])
    }
    pub fn validate_outputs(&mut self, files: &Sources, ports: &[String]) -> Res<Verdict> {
        self.validate_frame(files, ports, false)
    }
    // One frame for identical inputs. Edits must pin their predecessor first.
    pub fn validate_snapshot(&mut self, files: &Sources, ports: &[String]) -> Res<Verdict> {
        if self.cache_dir.is_some() {
            self.ask(b'P', files)?;
            self.validate_outputs(files, ports)
        } else {
            self.validate_frame(files, ports, true)
        }
    }
    fn validate_frame(&mut self, files: &Sources, ports: &[String], fresh: bool) -> Res<Verdict> {
        self.cache_stats = (0, 0);
        // The live engine retains the active image. Avoid hashing, decrypting
        // and retransmitting the same image on repeated warm validations.
        let mode = if fresh {
            b'B'
        } else if self.cache_dir.is_some() && &self.resident != files {
            b'K'
        } else {
            b'V'
        };
        let response = self.request(mode, files, ports)?;
        let (fields, evidence) = response
            .split_once('\0')
            .ok_or_else(|| fault("E_WORKER", "missing verification record"))?;
        let (evidence, wire) = evidence
            .split_once('\0')
            .ok_or_else(|| fault("E_WORKER", "missing typed output"))?;
        let fields = if self.cache_dir.is_some() {
            if mode == b'K' {
                self.resident = files.clone();
            }
            let (hits, compiled) = self.cache_stats;
            format!(r#"{fields},"bytecode_hits":{hits},"bytecode_compiled":{compiled}"#)
        } else {
            fields.into()
        };
        Ok(Verdict {
            wire: wire.to_owned(),
            fields,
            evidence: evidence.into(),
        })
    }
    pub fn ask(&mut self, mode: u8, files: &Sources) -> Res<String> {
        self.request(mode, files, &[])
    }
    pub fn request(&mut self, mode: u8, files: &Sources, args: &[String]) -> Res<String> {
        if files.is_empty()
            || files.len() > MAX_MODULES
            || files.values().map(String::len).sum::<usize>() > MAX_INPUT
        {
            return Err(fault(
                "E_LIMIT",
                "expected 1..64 modules and at most 512 KiB total",
            ));
        }
        let cached = self.prefetched.take().filter(|_| mode == b'K');
        let wire = if cached.is_some() && &self.pinned == files {
            b'H'
        } else {
            mode
        };
        let mut bytes = vec![wire | ((crate::compact() as u8) << 7), files.len() as u8];
        if wire != b'H' {
            for (name, src) in files {
                if src.len() > MAX_FILE || name.len() > 128 {
                    return Err(fault("E_LIMIT", "module too large"));
                }
                put(&mut bytes, name).map_err(ioerr)?;
                put(&mut bytes, src).map_err(ioerr)?;
            }
        }
        let mut batch = None;
        if mode == b'K' {
            let dir = self
                .cache_dir
                .as_ref()
                .ok_or_else(|| fault("E_WORKER", "cache not initialized"))?;
            let input = if let Some(prefetched) = cached {
                prefetched.retarget(dir, files, &self.pinned)
            } else {
                cache::Batch::open(dir, files, &self.pinned, self.bundle)
            };
            input.append(&mut bytes).map_err(ioerr)?;
            batch = Some(input);
        }
        if matches!(
            mode,
            b'A' | b'I' | b'Q' | b'X' | b'F' | b'T' | b'U' | b'V' | b'K' | b'B'
        ) {
            if args.len() > 255
                || args.iter().any(|s| {
                    s.len()
                        > if matches!(mode, b'A' | b'U') && s.starts_with("text:") {
                            4101
                        } else if mode == b'A' {
                            128
                        } else {
                            257
                        }
                })
            {
                return Err(fault("E_LIMIT", "too many or too long arguments"));
            }
            bytes.push(args.len() as u8);
            for arg in args {
                put(&mut bytes, arg).map_err(ioerr)?
            }
        }
        let prefetch = (self.bundle && mode == b'P').then_some(files);
        let result = self.exchange(bytes, prefetch);
        if result.is_err() || !matches!(mode, b'P' | b'V') {
            self.resident.clear();
        }
        if result.is_ok() && mode == b'P' && self.cache_dir.is_some() {
            self.pinned = files.clone();
        }
        if matches!(mode, b'K' | b'V' | b'B') {
            self.cache_stats = self.reply.stats;
        }
        if result.is_ok() {
            if let (Some(dir), Some(batch)) = (&self.cache_dir, batch) {
                batch.publish(dir, std::mem::take(&mut self.reply.modules));
            }
        }
        result
    }
    pub fn rows(&mut self, name: &str, state: Option<&str>, lines: &[String]) -> Res<String> {
        if name.len() > 257
            || state.is_some_and(|s| s.len() > 4096)
            || lines.len() > 32
            || lines.iter().any(|s| s.len() > 4096)
        {
            return Err(fault("E_LIMIT", "invalid batch size or argument length"));
        }
        let mut frame = vec![b'L', lines.len() as u8, u8::from(state.is_some())];
        if let Some(state) = state {
            put(&mut frame, state).map_err(ioerr)?;
        }
        put(&mut frame, name).map_err(ioerr)?;
        for line in lines {
            put(&mut frame, line).map_err(ioerr)?;
        }
        self.exchange(frame, None)
    }
    fn exchange(&mut self, bytes: Vec<u8>, prefetch: Option<&Sources>) -> Res<String> {
        // Never accept a late reply as the verdict for another candidate.
        // Only a complete response to this request may reopen the channel.
        let dead = || fault("E_WORKER", "worker unavailable; reload session");
        if self.poisoned {
            return Err(dead());
        }
        self.poisoned = true;
        self.tx.send(bytes).map_err(|_| dead())?;
        self.reply = CacheReply::default();
        let start = std::time::Instant::now();
        // Let the trusted controller authenticate the package while the child
        // independently parses and pins it. A failed pin cannot expose these
        // speculative bytes to a subsequent validation request.
        let batch = if let (Some(dir), Some(files)) = (&self.cache_dir, prefetch) {
            Some(cache::Batch::open(dir, files, files, true))
        } else {
            None
        };
        let (msg, reply) = match self
            .rx
            .recv_timeout(Duration::from_secs(5).saturating_sub(start.elapsed()))
        {
            Ok(Ok(m)) => m,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let _ = self.process.kill();
                return Err(fault(
                    "E_TIMEOUT",
                    "worker exceeded five seconds; restart session",
                ));
            }
            _ => return Err(dead()),
        };
        self.reply = reply;
        if let Some(fields) = msg.strip_prefix('+') {
            self.prefetched = batch;
            self.poisoned = false;
            Ok(fields.to_string())
        } else if let Some(d) = msg.strip_prefix('-') {
            self.poisoned = false;
            Err(d.to_string())
        } else {
            Err(dead())
        }
    }
}
