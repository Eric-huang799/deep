//! An owned genesis pins a key and a per-project identity. An approval
//! authorizes one exact transition. Signed releases never mutate old policy.
use super::*;
use crate::owner;

#[derive(Default)]
pub(super) struct Authority {
    pub(super) key: Option<Vec<u8>>,
    // The incident digest changes every time an inactive object is revoked.
    lifts: BTreeMap<String, String>,
}
pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|v| format!("{v:02x}")).collect()
}
pub(super) fn decode(text: &str, len: usize) -> Res<Vec<u8>> {
    if text.len() != 2 * len
        || !text
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err(corrupted());
    }
    (0..len)
        .map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).map_err(|_| corrupted()))
        .collect()
}
pub(super) fn blob(file: &Path, n: usize, code: &str) -> Res<Vec<u8>> {
    if !fs::symlink_metadata(file).map_err(ioerr)?.is_file() {
        return Err(fault(code, "expected a regular binary file"));
    }
    let mut bytes = Vec::new();
    File::open(file)
        .map_err(ioerr)?
        .take((n + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(ioerr)?;
    if bytes.len() != n {
        return Err(fault(code, "unexpected binary length"));
    }
    Ok(bytes)
}
fn nonce() -> Res<String> {
    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptGenRandom(alg: *mut std::ffi::c_void, buf: *mut u8, len: u32, flags: u32) -> i32;
    }
    let mut data = [0u8; 16];
    // SAFETY: system-preferred RNG takes no handle and fills the fixed 16-byte buffer.
    if unsafe { BCryptGenRandom(std::ptr::null_mut(), data.as_mut_ptr(), 16, 2) } != 0 {
        return Err(fault(
            "E_OWNER",
            "unable to assign a unique project or incident id",
        ));
    }
    Ok(hex(&data))
}
fn proposal(
    operation: &str,
    root: &str,
    parent: &str,
    version: &str,
    files: &BTreeMap<String, String>,
) -> String {
    let mut msg=format!("Deep approval v1\noperation {operation}\nproject {root}\nparent {parent}\nversion {version}\n");
    for (name, digest) in files {
        msg += &format!("module {name} {digest}\n")
    }
    msg
}
fn lift_text(
    root: &str,
    parent: &str,
    v: &str,
    files: &BTreeMap<String, String>,
    id: &str,
    event: &str,
) -> String {
    proposal("unrevoke", root, parent, v, files) + &format!("source {id}\nincident {event}\n")
}
impl Authority {
    pub(super) fn init(p: Option<&Path>) -> Res<(Self, String)> {
        let Some(file) = p else {
            return Ok((Self::default(), "init".into()));
        };
        let key = blob(file, 72, "E_OWNER")?;
        owner::validate_public(&key)?;
        let action = format!("owner.{}.{}", nonce()?, hex(&key));
        Ok((
            Self {
                key: Some(key),
                ..Self::default()
            },
            action,
        ))
    }
    fn key(&self) -> Res<&[u8]> {
        self.key.as_deref().ok_or_else(|| {
            fault(
                "E_OWNER",
                "this project has no owner key; initialize a new owned project",
            )
        })
    }
    pub(super) fn replay(base: &Path, history: &mut [Release]) -> Res<Self> {
        let first = history.first().ok_or_else(corrupted)?;
        let owned = first.owned;
        if history.iter().any(|r| r.owned != owned) {
            return Err(corrupted());
        }
        if !first.files.contains_key("checks") {
            return Err(corrupted());
        }
        if !owned {
            if first.action != "init"
                || history.iter().any(|r| {
                    r.files.get("checks") != first.files.get("checks")
                        || r.action.starts_with("rebaseline.")
                        || r.action.starts_with("unrevoke.")
                        || r.action.starts_with("owner.")
                })
            {
                return Err(corrupted());
            }
            return Ok(Self::default());
        }
        let (unique, raw) = first
            .action
            .strip_prefix("owner.")
            .and_then(|s| s.split_once('.'))
            .ok_or_else(corrupted)?;
        decode(unique, 16)?;
        let key = decode(raw, 72)?;
        owner::validate_public(&key)?;
        let mut lifts = BTreeMap::new();
        let mut baseline = 0;
        let root = first.id.clone();
        for i in 1..history.len() {
            let prev = &history[i - 1];
            let r = &history[i];
            if let Some(sig) = r.action.strip_prefix("rebaseline.") {
                let text = proposal("rebaseline", &root, &prev.id, &r.version, &r.files);
                owner::verify(&key, text.as_bytes(), &decode(sig, 64)?)?;
                baseline = i;
            } else if let Some(receipt) = r.action.strip_prefix("unrevoke.") {
                let data = object(base, receipt)?;
                let parts: Vec<_> = data.split(' ').collect();
                let [id, event, sig] = parts.as_slice() else {
                    return Err(corrupted());
                };
                if !valid_id(id) || !valid_id(event) || prev.files != r.files {
                    return Err(corrupted());
                }
                let text = lift_text(&root, &prev.id, &r.version, &r.files, id, event);
                owner::verify(&key, text.as_bytes(), &decode(sig, 64)?)?;
                lifts.insert(id.to_string(), event.to_string());
            } else if !matches!(r.action.as_str(), "commit" | "patch" | "merge")
                && !r.action.starts_with("restore.")
            {
                return Err(corrupted());
            }
            if !r.files.contains_key("checks")
                || r.files.get("checks") != history[baseline].files.get("checks")
            {
                return Err(corrupted());
            }
            history[i].baseline = baseline;
        }
        Ok(Self {
            key: Some(key),
            lifts,
        })
    }
    fn active_ban(&self, base: &Path, id: &str) -> Res<Option<String>> {
        let dir = base.join("revoked");
        if !fs::symlink_metadata(&dir).map_err(ioerr)?.is_dir() {
            return Err(fault("E_POLICY", "revocation directory unavailable"));
        }
        let path = dir.join(id);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(ioerr(e)),
            Ok(meta) if !meta.is_file() => return Err(corrupted()),
            _ => (),
        }
        let event = hash(read(&path, 256)?.as_bytes());
        if self.lifts.get(id) == Some(&event) {
            Ok(None)
        } else {
            Ok(Some(event))
        }
    }
    pub(super) fn allowed(&self, base: &Path, id: &str) -> Res<()> {
        if self.active_ban(base, id)?.is_some() {
            return Err(fault(
                "E_REVOKED",
                "a module in this candidate has been revoked",
            ));
        }
        Ok(())
    }
    pub(super) fn revoke(&self, base: &Path, id: &str, v: &str) -> Res<()> {
        self.allowed(base, id)?;
        let dir = base.join("revoked");
        let token = nonce()?;
        let temp = dir.join(format!("pending-{token}"));
        write_new(&temp, &format!("{v} {token}"))?;
        fs::rename(temp, dir.join(id)).map_err(ioerr)
    }
}
impl Repo {
    pub(super) fn policy(&self, v: Option<&String>) -> Res<String> {
        let r = if let Some(v) = v {
            self.find(v)?
        } else {
            self.latest()
        };
        let b = &self.history[r.baseline];
        let owner = self
            .authority
            .key
            .as_ref()
            .map(|k| quoted(&hash(k)))
            .unwrap_or_else(|| "null".into());
        Ok(format!(
            r#""project":{},"version":{},"baseline":{},"baseline_release":{},"owner_sha256":{}"#,
            quoted(&self.history[0].id),
            quoted(&r.version),
            quoted(&b.version),
            quoted(&b.id),
            owner
        ))
    }
    fn prepare(&self, base: &str, v: &str) -> Res<&[u8]> {
        crate::require_dual()?;
        if self.latest().version != base {
            return Err(stale());
        }
        if !label(v) || self.find(v).is_ok() {
            return Err(fault("E_LABEL", "invalid or duplicate release label"));
        }
        self.authority.key()
    }
    fn proposal_result(text: &str, path: &str, fields: &str) -> Res<String> {
        write_new(Path::new(path), text)?;
        Ok(format!(
            r#""published":false,"proposal_sha256":{},{}"#,
            quoted(&hash(text.as_bytes())),
            fields
        ))
    }
    pub(super) fn rebaseline(
        &mut self,
        op: &str,
        base: &str,
        v: &str,
        dir: &str,
        file: &str,
    ) -> Res<String> {
        let key = self.prepare(base, v)?;
        // Read exactly once: verification, acceptance and publication all see these bytes.
        let s = source_dir(Path::new(dir))?;
        let files = s
            .iter()
            .map(|(n, src)| (n.clone(), hash(src.as_bytes())))
            .collect();
        let text = proposal(
            "rebaseline",
            &self.history[0].id,
            &self.latest().id,
            v,
            &files,
        );
        let sig = if op == "rebaseline" {
            let raw = blob(Path::new(file), 64, "E_SIGNATURE")?;
            owner::verify(key, text.as_bytes(), &raw)?;
            Some(raw)
        } else {
            None
        };
        for id in files.values() {
            self.authority.allowed(&self.base, id)?
        }
        // A failing pin or failed publication cannot leak a new policy into the live worker.
        let mut w = Worker::at(&self.worker_path)?;
        w.enable_cache(&self.base.join("cache"));
        w.ask(b'P', &s)?;
        let fields = w.validate(&s)?;
        let Some(sig) = sig else {
            return Self::proposal_result(&text, file, &fields.fields);
        };
        let reply = self.publish(v, &format!("rebaseline.{}", hex(&sig)), &s, fields)?;
        self.worker = Some(w);
        Ok(reply)
    }
    pub(super) fn lift(
        &mut self,
        op: &str,
        base: &str,
        v: &str,
        old: &str,
        module: &str,
        file: &str,
    ) -> Res<String> {
        let key = self.prepare(base, v)?;
        let id = self
            .find(old)?
            .files
            .get(module)
            .ok_or_else(|| fault("E_MODULE", "unknown module"))?
            .clone();
        let event = self
            .authority
            .active_ban(&self.base, &id)?
            .ok_or_else(|| fault("E_NOT_REVOKED", "no active revocation for this source"))?;
        let text = lift_text(
            &self.history[0].id,
            &self.latest().id,
            v,
            &self.latest().files,
            &id,
            &event,
        );
        let sig = if op == "unrevoke" {
            let raw = blob(Path::new(file), 64, "E_SIGNATURE")?;
            owner::verify(key, text.as_bytes(), &raw)?;
            Some(raw)
        } else {
            None
        };
        let src = self.latest().sources(&self.base)?;
        let fields = self.validate(&src)?;
        let Some(sig) = sig else {
            return Self::proposal_result(&text, file, &fields.fields);
        };
        // Active markers cannot be overwritten. A concurrent lift changes HEAD
        // and thus fails publish's compare-and-swap.
        let receipt = format!("{id} {event} {}", hex(&sig));
        let action = format!("unrevoke.{}", hash(receipt.as_bytes()));
        let reply = self.publish_with_receipt(v, &action, &src, fields, Some(&receipt))?;
        self.authority.lifts.insert(id, event);
        Ok(reply)
    }
}
