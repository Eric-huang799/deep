//! Controller-only bytecode cache. The child never receives a path, an
//! encryption key, an executable image or an authority to issue a verdict.
use crate::{bytecode::cache::LIMIT, digest::hash};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicU64, Ordering},
        OnceLock,
    },
};

pub(super) fn key(module: &str, src: &str) -> String {
    static ABI: OnceLock<String> = OnceLock::new();
    let abi = ABI.get_or_init(|| {
        hash(
            concat!(
                "Deep bytecode 1\0",
                env!("CARGO_PKG_VERSION"),
                "\0",
                include_str!("parser.rs"),
                "\0",
                include_str!("model.rs"),
                "\0",
                include_str!("bytecode.rs"),
                "\0",
                include_str!("bytecode_cache.rs"),
                "\0",
                include_str!("engine.rs"),
                "\0",
                include_str!("jit.rs")
            )
            .as_bytes(),
        )
    });
    hash(format!("{abi}\0{module}\0{src}").as_bytes())
}

#[repr(C)]
struct Blob {
    size: u32,
    data: *mut u8,
}
impl Blob {
    fn from_slice(bytes: &[u8]) -> Self {
        Self {
            size: bytes.len() as u32,
            data: bytes.as_ptr().cast_mut(),
        }
    }
}

#[link(name = "crypt32")]
extern "system" {
    fn CryptProtectData(
        input: *const Blob,
        description: *const u16,
        entropy: *const Blob,
        reserved: *mut (),
        prompt: *mut (),
        flags: u32,
        output: *mut Blob,
    ) -> i32;
    fn CryptUnprotectData(
        input: *const Blob,
        description: *mut *mut u16,
        entropy: *const Blob,
        reserved: *mut (),
        prompt: *mut (),
        flags: u32,
        output: *mut Blob,
    ) -> i32;
}
#[link(name = "kernel32")]
extern "system" {
    fn LocalFree(handle: *mut u8) -> *mut u8;
}

const FILE_LIMIT: usize = LIMIT + (64 << 10);

fn dpapi(protect: bool, key: &str, input: &[u8]) -> Option<Vec<u8>> {
    if input.is_empty() || input.len() > FILE_LIMIT {
        return None;
    }
    let src = Blob::from_slice(input);
    let entropy = Blob::from_slice(key.as_bytes());
    let mut out = Blob {
        size: 0,
        data: null_mut(),
    };
    const NO_UI: u32 = 1;
    // SAFETY: both input slices are read-only for the synchronous API call;
    // a successful Windows allocation is copied while live, then freed once.
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &src,
                null(),
                &entropy,
                null_mut(),
                null_mut(),
                NO_UI,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &src,
                null_mut(),
                &entropy,
                null_mut(),
                null_mut(),
                NO_UI,
                &mut out,
            )
        };
        if ok == 0 || out.data.is_null() {
            return None;
        }
        let result = (out.size as usize <= FILE_LIMIT)
            .then(|| std::slice::from_raw_parts(out.data, out.size as usize).to_vec());
        LocalFree(out.data);
        result
    }
}

pub(super) fn load(dir: &Path, key: &str, budget: usize) -> Option<Vec<u8>> {
    let path = dir.join(format!("{key}.dpc"));
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > FILE_LIMIT as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(FILE_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    let plain = dpapi(false, key, &bytes)?;
    let (tag, code) = plain.split_at_checked(64)?;
    if code.is_empty() || code.len() > budget || tag != hash(code).as_bytes() {
        return None;
    }
    Some(code.to_vec())
}

pub(super) fn save(dir: &Path, key: &str, code: &[u8]) -> io::Result<()> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if code.is_empty() || code.len() > LIMIT {
        return Ok(());
    }
    let mut body = hash(code).into_bytes();
    body.extend(code);
    let Some(bytes) = dpapi(true, key, &body) else {
        return Ok(());
    };
    let file = dir.join(format!("{key}.dpc"));
    let tmp = dir.join(format!(
        ".{}-{}.tmp",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let written = f.write_all(&bytes);
    drop(f);
    // On a lost race, the previous complete entry or a miss is sufficient.
    if let Err(e) = written.and_then(|_| fs::rename(&tmp, file)) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

// A workspace validates many modules per package. Pay the protected file
// overhead once for their stable contents. Keep generated dependency values
// separate so a changed upstream result does not invalidate the whole image.
struct Part {
    standalone: Option<String>,
    base: bool,
    bytes: Vec<u8>,
}
pub(super) struct Batch {
    bundle: Option<String>,
    parts: Vec<Part>,
}
fn bundle_key(files: &crate::Sources) -> String {
    let mut input = String::from("Deep package 1\0");
    for (module, src) in files {
        if module != "deps" {
            input.push_str(&key(module, src));
        }
    }
    hash(input.as_bytes())
}
fn read_bundle(dir: &Path, id: &str, files: &crate::Sources) -> Option<Vec<Vec<u8>>> {
    let bytes = load(dir, id, LIMIT)?;
    let mut input = bytes.as_slice();
    let mut chunks = Vec::new();
    for module in files.keys() {
        if module != "deps" {
            let n = input.len();
            chunks.push(super::read_bytes(&mut input, n).ok()?);
        }
    }
    input.is_empty().then_some(chunks)
}
impl Batch {
    pub(super) fn open(
        dir: &Path,
        files: &crate::Sources,
        pinned: &crate::Sources,
        combine: bool,
    ) -> Self {
        let bundle = combine.then(|| bundle_key(files));
        let mut is_base = false;
        let mut chunks = bundle.as_ref().and_then(|id| read_bundle(dir, id, files));
        if combine && chunks.is_none() && files != pinned && files.keys().eq(pinned.keys()) {
            let id = bundle_key(pinned);
            if bundle.as_ref() != Some(&id) {
                is_base = true;
                chunks = read_bundle(dir, &id, pinned);
            }
        }
        let mut remaining = LIMIT;
        let mut chunks = chunks.unwrap_or_default().into_iter();
        let mut parts = Vec::with_capacity(files.len());
        for (module, src) in files {
            let mut part = if combine && module != "deps" {
                Part {
                    standalone: None,
                    base: is_base,
                    bytes: chunks.next().unwrap_or_default(),
                }
            } else {
                let id = key(module, src);
                let mut data = load(dir, &id, remaining);
                let mut base = false;
                if data.is_none() {
                    if let Some(old) = pinned.get(module).filter(|old| *old != src) {
                        base = true;
                        data = load(dir, &key(module, old), remaining);
                    }
                }
                Part {
                    standalone: Some(id),
                    base,
                    bytes: data.unwrap_or_default(),
                }
            };
            if part.bytes.len() > remaining {
                part.bytes.clear();
            }
            remaining -= part.bytes.len();
            parts.push(part);
        }
        Self { bundle, parts }
    }
    // The P request overlapped the original package read with parsing. If
    // the candidate differs, look for an exact target first (e.g. rollback),
    // then reuse the pinned bytes already in memory. Byte-identical modules
    // can share their original encoding without a round trip to the child.
    pub(super) fn retarget(
        mut self,
        dir: &Path,
        files: &crate::Sources,
        pinned: &crate::Sources,
    ) -> Self {
        if files == pinned {
            return self;
        }
        if !files.keys().eq(pinned.keys()) {
            return Self::open(dir, files, pinned, true);
        }
        let mut replacement = None;
        if files.iter().any(|(m, s)| m != "deps" && pinned[m] != *s) {
            let id = bundle_key(files);
            replacement = read_bundle(dir, &id, files).map(Vec::into_iter);
            self.bundle = Some(id);
        }
        let mut remaining = LIMIT;
        for ((module, src), part) in files.iter().zip(&mut self.parts) {
            let changed = pinned[module] != *src;
            if let Some(id) = &mut part.standalone {
                if changed {
                    *id = key(module, src);
                    if let Some(bytes) = load(dir, id, remaining) {
                        part.bytes = bytes;
                    } else {
                        part.base = true;
                    }
                }
            } else if let Some(chunks) = &mut replacement {
                part.bytes = chunks.next().unwrap_or_default();
            } else {
                part.base = changed;
            }
            if part.bytes.len() > remaining {
                part.bytes.clear();
            }
            remaining -= part.bytes.len();
        }
        self
    }
    pub(super) fn append(&self, frame: &mut Vec<u8>) -> io::Result<()> {
        frame.reserve(self.parts.iter().map(|p| 5 + p.bytes.len()).sum());
        for part in &self.parts {
            frame.push(part.base as u8);
            super::write_bytes(frame, &part.bytes)?;
        }
        Ok(())
    }
    pub(super) fn publish(mut self, dir: &Path, updates: Vec<Vec<u8>>) {
        if updates.len() != self.parts.len() {
            return;
        }
        let mut changed = false;
        for (part, update) in self.parts.iter_mut().zip(updates) {
            if let Some(id) = &part.standalone {
                if !update.is_empty() {
                    let _ = save(dir, id, &update);
                }
            } else {
                // Never relabel bytes for a pinned source as the current one,
                // even if the worker omitted an entry due to a size limit.
                if part.base {
                    part.bytes.clear();
                }
                if !update.is_empty() {
                    changed = true;
                    part.bytes = update;
                }
            }
        }
        if !changed {
            return;
        }
        if let Some(id) = self.bundle {
            let mut packed = Vec::new();
            for part in self.parts {
                if part.standalone.is_none() {
                    if packed.len() + 4 + part.bytes.len() > LIMIT {
                        return;
                    }
                    if super::write_bytes(&mut packed, &part.bytes).is_err() {
                        return;
                    }
                }
            }
            let _ = save(dir, &id, &packed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{engine::Engine, Sources};

    fn sources(dep: &str) -> Sources {
        Sources::from([
            (
                "app".into(),
                "module app; fn main()->I64 { return dep.answer()+1; }".into(),
            ),
            ("dep".into(), format!("module dep; fn answer()->{dep}")),
            (
                "checks".into(),
                "module checks; fn test_main()->Bool { return app.main()==42; }".into(),
            ),
        ])
    }

    #[test]
    fn disk_hits_require_current_import_signatures_and_reexecute_checks() {
        let files = sources("I64 {return 41;}");
        let mut producer = Engine::default();
        producer.evaluate(b'P', &files, &[]).unwrap();
        producer.cache_input = Some(Default::default());
        producer.evaluate(b'V', &files, &[]).unwrap();
        assert_eq!(producer.cache_stats, (0, 3));
        let run = |dep: &str| {
            let mut fresh = Engine::default();
            let files = sources(dep);
            fresh.evaluate(b'P', &files, &[]).unwrap();
            fresh.cache_input = Some(
                producer
                    .cache_output
                    .iter()
                    .filter(|(name, _)| name.as_str() != "dep")
                    .map(|(name, body)| (name.clone(), (false, body.clone())))
                    .collect(),
            );
            let result = fresh.evaluate(b'V', &files, &[]);
            (result, fresh.cache_stats, fresh.cache_output)
        };
        let (result, stats, _) = run("I64 {return 41;}");
        result.unwrap();
        assert_eq!(stats, (2, 1));
        let (result, stats, published) = run("I64 {return 42;}");
        assert_eq!(result.unwrap_err().code, "E_TEST");
        assert_eq!(stats, (2, 1));
        assert!(published.is_empty());
        let (result, stats, published) = run("Bool {return true;}");
        assert_eq!(result.unwrap_err().code, "E_TYPE");
        assert_eq!(stats, (0, 1));
        assert!(published.is_empty());
    }

    #[test]
    fn envelope_rejects_different_source_or_damage() {
        let key1 = key("app", "module app; fn main()->I64 {return 1;}");
        let key2 = key("app", "module app; fn main()->I64 {return 2;}");
        let plain = b"checked module";
        let mut encrypted = dpapi(true, &key1, plain).unwrap();
        assert_eq!(dpapi(false, &key1, &encrypted).unwrap(), plain);
        assert_ne!(
            dpapi(false, &key2, &encrypted).as_deref(),
            Some(plain.as_slice())
        );
        encrypted.truncate(encrypted.len() / 2);
        assert!(dpapi(false, &key1, &encrypted).is_none());
    }
}
