//! Optional packs of original release manifests. Only HEAD and the links in
//! digest-checked manifests determine ancestry; pack metadata grants no trust.
use crate::{digest::hash, fault, ioerr, Res};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

const DIR: &str = "index-v1";
const MAGIC: &[u8; 8] = b"DEEPIDX\x01";
pub(crate) const STRIDE: usize = 64;
const LIMIT: usize = 150_000;
const MAX_RECORD: usize = 256 * 1024;
const MAX_PACK: usize = 12 + STRIDE * (4 + MAX_RECORD);
pub(crate) const MAX_TOTAL: usize = 512 * 1024 * 1024;
type Entry = (String, String);

pub(crate) fn due(count: usize) -> bool {
    (1..=LIMIT).contains(&count) && count % STRIDE == 0
}

fn digest(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

// Both stores use the first three fields "format label parent". The caller
// still decodes the full manifest and enforces its normal governance rules.
fn parent(text: &str) -> Option<&str> {
    let id = text.lines().next()?.split_ascii_whitespace().nth(2)?;
    (id == "-" || digest(id)).then_some(id)
}

fn read_pack(file: &Path) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(file).ok()?;
    if !meta.is_file() || meta.len() > MAX_PACK as u64 {
        return None;
    }
    let mut buf = Vec::with_capacity(meta.len() as usize);
    File::open(file)
        .ok()?
        .take((MAX_PACK + 1) as u64)
        .read_to_end(&mut buf)
        .ok()?;
    (buf.len() <= MAX_PACK).then_some(buf)
}

fn number(buf: &mut &[u8]) -> Option<usize> {
    let (word, rest) = buf.split_at_checked(4)?;
    *buf = rest;
    Some(u32::from_le_bytes(word.try_into().ok()?) as usize)
}

/// Presence only. If this returns true and load fails, switch to loose reads
/// for the rest of this open. Repeatedly retrying a missing early pack from
/// each newer boundary would make recovery quadratic in history length.
pub(crate) fn available(base: &Path, id: &str) -> bool {
    digest(id) && base.join(DIR).join(format!("{id}.dhi")).is_file()
}

/// Return a complete, oldest-first prefix or a cache miss. Drop the whole
/// result on any broken link, including one at a segment boundary.
pub(crate) fn load(base: &Path, head: &str) -> Option<Vec<Entry>> {
    let dir = base.join(DIR);
    if !digest(head) || !fs::symlink_metadata(&dir).ok()?.is_dir() {
        return None;
    }
    let mut id = head.to_owned();
    let mut remaining = None;
    let mut result = Vec::new();
    let mut budget = MAX_TOTAL;
    loop {
        let data = read_pack(&dir.join(format!("{id}.dhi")))?;
        let mut bytes = data.strip_prefix(MAGIC)?;
        let total = number(&mut bytes)?;
        if !(1..=LIMIT).contains(&total) || remaining.is_some_and(|n| total != n) {
            return None;
        }
        let n = (total - 1) % STRIDE + 1;
        for _ in 0..n {
            let len = number(&mut bytes)?;
            if len > MAX_RECORD {
                return None;
            }
            budget = budget.checked_sub(len)?;
            let (raw, rest) = bytes.split_at_checked(len)?;
            bytes = rest;
            if hash(raw) != id {
                return None;
            }
            let text = std::str::from_utf8(raw).ok()?;
            let prev = parent(text)?.to_owned();
            result.push((id, text.to_owned()));
            id = prev;
        }
        if !bytes.is_empty() || (total == n) != (id == "-") {
            return None;
        }
        if id == "-" {
            result.reverse();
            return Some(result);
        }
        remaining = Some(total - n);
    }
}

fn invalid() -> String {
    fault("E_INTEGRITY", "invalid history checkpoint input")
}

fn write_pack(base: &Path, total: usize, entries: &[Entry], before: Option<&str>) -> Res<()> {
    if !(1..=LIMIT).contains(&total) || entries.len() != (total - 1) % STRIDE + 1 {
        return Err(invalid());
    }
    let head = entries.last().ok_or_else(invalid)?.0.as_str();
    let mut expected = head;
    let mut bytes = MAGIC.to_vec();
    bytes.extend_from_slice(&(total as u32).to_le_bytes());
    for (id, text) in entries.iter().rev() {
        if id != expected || text.len() > MAX_RECORD || hash(text.as_bytes()) != *id {
            return Err(invalid());
        }
        expected = parent(text).ok_or_else(invalid)?;
        bytes.extend_from_slice(&(text.len() as u32).to_le_bytes());
        bytes.extend_from_slice(text.as_bytes());
    }
    if (total == entries.len()) != (expected == "-") || before.is_some_and(|id| expected != id) {
        return Err(invalid());
    }
    let dir = base.join(DIR);
    fs::create_dir_all(&dir).map_err(ioerr)?;
    if !fs::symlink_metadata(&dir).map_err(ioerr)?.is_dir() {
        return Err(invalid());
    }
    let dst = dir.join(format!("{head}.dhi"));
    if read_pack(&dst).as_deref() == Some(bytes.as_slice()) {
        return Ok(());
    }
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let tmp = dir.join(format!(
        "tmp-{}-{}-{head}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    let mut f = File::create_new(&tmp).map_err(ioerr)?;
    let write = f.write_all(&bytes).and_then(|_| f.sync_all());
    drop(f);
    write.and_then(|_| fs::rename(&tmp, &dst)).map_err(|err| {
        let _ = fs::remove_file(&tmp);
        ioerr(err)
    })
}

/// Automatic maintenance only writes the newest aligned pack.
pub(crate) fn append(base: &Path, count: usize, tail: &[Entry]) -> Res<()> {
    if !due(count) {
        return Err(invalid());
    }
    write_pack(base, count, tail, None)
}

/// Explicit maintenance follows a full replay from loose objects. Rebuild
/// missing or stale packs, including an optional short pack for the last tip.
pub(crate) fn checkpoint(base: &Path, history: &[Entry]) -> Res<()> {
    if !(1..=LIMIT).contains(&history.len()) {
        return Err(invalid());
    }
    let mut budget = MAX_TOTAL;
    for (_, text) in history {
        budget = budget
            .checked_sub(text.len())
            .ok_or_else(|| fault("E_LIMIT", "history byte budget exhausted"))?;
    }
    let mut before = "-";
    let mut total = 0;
    for entries in history.chunks(STRIDE) {
        total += entries.len();
        write_pack(base, total, entries, Some(before))?;
        before = history[total - 1].0.as_str();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            static ID: AtomicU64 = AtomicU64::new(0);
            let root = std::env::var_os("DEEP_TEST_TMP")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir);
            fs::create_dir_all(&root).unwrap();
            let dir = root.canonicalize().unwrap().join(format!(
                "deep-pack-{}-{}",
                std::process::id(),
                ID.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
        fn pack(&self, entry: &Entry) -> PathBuf {
            self.0.join(DIR).join(format!("{}.dhi", entry.0))
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn chain(n: usize) -> Vec<Entry> {
        let mut id = "-".to_owned();
        (1..=n)
            .map(|i| {
                let text = format!("deep-4 v{i} {id} action\nUTF-8 历史 {i}\n");
                id = hash(text.as_bytes());
                (id.clone(), text)
            })
            .collect()
    }

    #[test]
    fn automatic_boundaries_and_partial_manual_tip() {
        let lab = Temp::new();
        let history = chain(129);
        assert!(!due(0) && !due(63) && due(64) && due(128) && !due(129));
        assert!(append(&lab.0, 128, &history[..128]).is_err());
        append(&lab.0, 128, &history[64..128]).unwrap();
        assert!(available(&lab.0, &history[127].0));
        assert!(!available(&lab.0, &history[63].0));
        assert!(load(&lab.0, &history[127].0).is_none());
        append(&lab.0, 64, &history[..64]).unwrap();
        assert_eq!(load(&lab.0, &history[127].0).unwrap(), history[..128]);
        assert!(load(&lab.0, &history[128].0).is_none());
        checkpoint(&lab.0, &history).unwrap();
        assert_eq!(load(&lab.0, &history[128].0).unwrap(), history);
        assert_eq!(fs::read_dir(lab.0.join(DIR)).unwrap().count(), 3);
        assert_eq!(
            fs::metadata(lab.pack(&history[128])).unwrap().len(),
            16 + history[128].1.len() as u64
        );
    }

    #[test]
    fn malformed_packs_are_misses_and_repairable() {
        let lab = Temp::new();
        let history = chain(130);
        checkpoint(&lab.0, &history).unwrap();
        let head = &history[129].0;
        let file = lab.pack(&history[63]);
        let valid = fs::read(&file).unwrap();
        let mut extra = valid.clone();
        extra.push(0);
        let mut altered = valid.clone();
        *altered.last_mut().unwrap() ^= 1;
        let mut oversized = valid.clone();
        oversized[12..16].fill(255);
        let mut wrong_count = valid.clone();
        wrong_count[8..12].copy_from_slice(&128u32.to_le_bytes());
        for damaged in [
            vec![],
            valid[..15].to_vec(),
            extra,
            altered,
            oversized,
            wrong_count,
            fs::read(lab.pack(&history[127])).unwrap(),
        ] {
            fs::write(&file, damaged).unwrap();
            assert!(load(&lab.0, head).is_none());
        }
        checkpoint(&lab.0, &history).unwrap();
        assert_eq!(fs::read(&file).unwrap(), valid);
        assert_eq!(load(&lab.0, head).unwrap(), history);
        assert!(load(&lab.0, "../HEAD").is_none());
    }

    #[test]
    fn digest_and_link_checks_apply_to_writers() {
        let lab = Temp::new();
        let mut history = chain(65);
        history[64].1 = format!("deep-4 skipped {} action", history[62].0);
        history[64].0 = hash(history[64].1.as_bytes());
        assert!(checkpoint(&lab.0, &history).is_err());
        assert!(!lab.pack(&history[64]).exists());
        history[1].1.push('!');
        assert!(append(&lab.0, 64, &history[..64]).is_err());
        assert!(checkpoint(&lab.0, &[]).is_err());
        assert!(checkpoint(&lab.0, &history[2..3]).is_err());
    }

    /// Measures pack I/O and hashing in isolation. These are synthetic record
    /// envelopes, not publications, accepted Deep programs or signed releases.
    #[test]
    #[ignore = "use --release --ignored --nocapture to time the synthetic index"]
    fn synthetic_index_100k() {
        use std::time::Instant;
        let lab = Temp::new();
        let history = chain(100_000);
        let count = history.len();
        let head = &history[count - 1].0;
        let raw: usize = history.iter().map(|x| x.1.len()).sum();
        let start = Instant::now();
        checkpoint(&lab.0, &history).unwrap();
        let build_ms = start.elapsed().as_secs_f64() * 1000.;
        let mut disk = 0;
        let mut packs = 0;
        for entry in fs::read_dir(lab.0.join(DIR)).unwrap() {
            disk += entry.unwrap().metadata().unwrap().len() as usize;
            packs += 1;
        }
        assert_eq!(packs, count.div_ceil(STRIDE));
        assert_eq!(disk, raw + 4 * count + 12 * packs);
        println!("index_csv,phase,sample,records,packs,raw_bytes,index_bytes,ms");
        println!("index_csv,write,1,{count},{packs},{raw},{disk},{build_ms:.4}");
        for i in 1..=7 {
            let start = Instant::now();
            let restored = load(&lab.0, head).unwrap();
            let read_ms = start.elapsed().as_secs_f64() * 1000.;
            assert_eq!(restored, history);
            println!("index_csv,load,{i},{count},{packs},{raw},{disk},{read_ms:.4}");
        }
    }
}
