//! A controller enrolls one key at the first w3 release. Each subsequent
//! publication is a detached, parent-bound approval. A delegated key may
//! change source only in packages named in earlier Owner grants.
use super::*;
use crate::owner;
use governance::{blob, hex};

pub(super) fn enroll(owner: Option<&Path>) -> Res<String> {
    match owner {
        None => Ok("-".into()),
        Some(path) => Ok(governance::Authority::init(Some(path))?.1),
    }
}
pub(super) fn public(path: &str) -> Res<Vec<u8>> {
    let bytes = blob(Path::new(path), 72, "E_OWNER")?;
    owner::validate_public(&bytes)?;
    Ok(bytes)
}
fn denied() -> String {
    fault(
        "E_SCOPE",
        "key lacks permission for this operation or package",
    )
}
#[derive(Default)]
pub(super) struct Policy {
    owner: Option<Vec<u8>>,
    root: String,
    grants: BTreeSet<(String, String)>,
    signed: usize,
    // Only the most recent verified approval is retained. Historical policy
    // queries reconstruct the prefix ending at the requested version.
    last: Option<Receipt>,
}

struct Receipt {
    public: Vec<u8>,
    signature: Vec<u8>,
    message: String,
}

pub(super) struct Transition<'a> {
    pub parent: &'a str,
    pub graph: &'a str,
    pub op: &'a str,
    pub from: &'a str,
    pub version: &'a str,
    pub target: &'a str,
    pub origin: &'a str,
    pub before: &'a State,
    pub after: &'a State,
    pub prior_key: &'a str,
    pub key: &'a str,
}

impl Policy {
    pub(super) fn owned(&self) -> bool {
        self.owner.is_some()
    }
    pub(super) fn access(&self, public: &[u8], op: &str, target: &str) -> Res<()> {
        let owner = self
            .owner
            .as_ref()
            .ok_or_else(|| fault("E_OWNER", "workspace has no enrolled owner"))?;
        if owner == public {
            return Ok(());
        }
        let id = hash(public);
        if matches!(op, "grant" | "revoke")
            || target == "-"
            || target.split(',').any(|t| {
                let p = t.split('.').next().unwrap_or_default();
                !self.grants.contains(&(p.into(), id.clone()))
            })
        {
            return Err(denied());
        }
        Ok(())
    }

    pub(super) fn message(&self, public: &[u8], t: &Transition<'_>) -> Res<String> {
        self.access(public, t.op, t.target)?;
        let signer = hash(public);
        let mut msg = format!(
            "Deep workspace approval v1\nworkspace {}\nparent {}\ngraph {}\nsigner {}\noperation {}\nbase {}\nversion {}\ntarget {}\norigin {}\nprevious {}\nstate {}\n",
            self.root,t.parent,t.graph,signer,t.op,t.from,t.version,t.target,t.origin,t.prior_key,t.key
        );
        if matches!(t.op, "grant" | "revoke") {
            if t.prior_key != t.key || !t.before.contains_key(t.target) {
                return Err(unknown());
            }
            let delegate = governance::decode(t.origin, 72)?;
            owner::validate_public(&delegate)?;
            if self.owner.as_deref() == Some(&delegate) {
                return Err(fault("E_SCOPE", "cannot delegate or revoke the owner key"));
            }
            let id = hash(&delegate);
            if self.grants.contains(&(t.target.into(), id.clone())) == (t.op == "grant") {
                return Err(fault(
                    "E_SCOPE",
                    "grant already present or absent on revocation",
                ));
            }
            if t.op == "grant" && self.grants.len() >= 4096 {
                return Err(fault("E_LIMIT", "at most 4096 active package delegations"));
            }
            msg += &format!("delegate {id}\n");
        } else {
            // Compare actual source hashes, including for a historical approval.
            // Downstream evidence can legitimately change outside these packages.
            let targets = t
                .target
                .split(',')
                .filter_map(|s| s.split('.').next())
                .collect::<BTreeSet<_>>();
            for (p, after) in t.after {
                let before = t.before.get(p).ok_or_else(corrupted)?;
                if before.src != after.src {
                    if !(targets.contains(p.as_str()) || (t.op == "rollback" && t.target == "-")) {
                        return Err(denied());
                    }
                    msg += &format!("source {p} {} {}\n", before.src, after.src);
                }
            }
        }
        Ok(msg)
    }

    // Do not let an earlier verification, or a manifest loaded via a
    // checkpoint, stand in for authenticating an approval under its own grants.
    pub(super) fn replay(base: &Path, graph: &Graph, rows: &[(String, String)]) -> Res<Self> {
        let Some((root, entry)) = rows.first() else {
            return Ok(Self::default());
        };
        let cols: Vec<_> = entry.split_ascii_whitespace().collect();
        let mut policy = Self::default();
        if cols[9] == "-" {
            if rows.iter().skip(1).any(|(_, line)| {
                !line.ends_with(" -\n")
                    || matches!(
                        line.split_ascii_whitespace().nth(3),
                        Some("grant" | "revoke")
                    )
            }) {
                return Err(corrupted());
            }
            return Ok(policy);
        }
        let (nonce, key) = cols[9]
            .strip_prefix("owner.")
            .and_then(|s| s.split_once('.'))
            .ok_or_else(corrupted)?;
        governance::decode(nonce, 16)?;
        let bytes = governance::decode(key, 72)?;
        owner::validate_public(&bytes)?;
        policy.owner = Some(bytes);
        policy.root = root.clone();
        let mut prev_key = cols[5];
        let mut prev = decode(base, prev_key, graph)?;
        for (_, raw) in &rows[1..] {
            let c: Vec<_> = raw.split_ascii_whitespace().collect();
            let (signer, sig) = c[9]
                .strip_prefix("sig.")
                .and_then(|s| s.split_once('.'))
                .ok_or_else(corrupted)?;
            let public = governance::decode(signer, 72)?;
            let signature = governance::decode(sig, 64)?;
            let next = decode(base, c[5], graph)?;
            let t = Transition {
                parent: c[2],
                graph: c[4],
                op: c[3],
                from: c[7],
                version: c[1],
                target: c[6],
                origin: c[8],
                prior_key: prev_key,
                key: c[5],
                before: &prev,
                after: &next,
            };
            let message = policy.message(&public, &t)?;
            owner::verify(&public, message.as_bytes(), &signature)?;
            policy.last = Some(Receipt {
                public,
                signature,
                message,
            });
            if matches!(t.op, "grant" | "revoke") {
                let binding = (
                    t.target.to_owned(),
                    hash(&governance::decode(t.origin, 72)?),
                );
                if t.op == "grant" {
                    policy.grants.insert(binding);
                } else {
                    policy.grants.remove(&binding);
                }
            }
            prev_key = c[5];
            prev = next;
            policy.signed += 1;
        }
        Ok(policy)
    }

    pub(super) fn report(&self, repo: &Project, requested: Option<&str>) -> Res<String> {
        let v = requested.unwrap_or(&repo.version);
        repo.key(v)?;
        let past;
        let a = if v == repo.version {
            self
        } else if repo.chain.raw[..repo.approvals_start]
            .iter()
            .any(|(_, r)| r.split_ascii_whitespace().nth(1) == Some(v))
        {
            past = Self::default();
            &past
        } else {
            let rows = &repo.chain.raw[repo.approvals_start..];
            let index = rows
                .iter()
                .position(|(_, r)| r.split_ascii_whitespace().nth(1) == Some(v))
                .ok_or_else(corrupted)?;
            past = Self::replay(&repo.base, &repo.graph, &rows[..=index])?;
            &past
        };
        let grants = a
            .grants
            .iter()
            .map(|(name, id)| {
                format!(
                    r#"{{"package":{},"key_sha256":{}}}"#,
                    quoted(name),
                    quoted(id)
                )
            })
            .collect::<Vec<_>>();
        let key = a
            .owner
            .as_ref()
            .map_or("null".into(), |key| quoted(&hash(key)));
        let anchored = if a.owned() {
            quoted(&a.root)
        } else {
            "null".into()
        };
        let mut result = format!(
            r#""version":{},"workspace_id":{anchored},"owner_sha256":{key},"requires_signature":{},"verified_signatures":{},"grants":[{}]"#,
            quoted(v),
            a.owned(),
            a.signed,
            grants.join(",")
        );
        if let Some(receipt) = &a.last {
            result += &format!(
                r#","signer_sha256":{},"proposal_sha256":{}"#,
                quoted(&hash(&receipt.public)),
                quoted(&hash(receipt.message.as_bytes()))
            );
            if !crate::compact() {
                result += &format!(
                    r#","signer_public_hex":{},"signature_hex":{},"proposal":{}"#,
                    quoted(&hex(&receipt.public)),
                    quoted(&hex(&receipt.signature)),
                    quoted(&receipt.message)
                );
            }
        }
        Ok(result)
    }
}

pub(super) fn approval(key: &[u8], file: &str, msg: &str) -> Res<String> {
    let sig = blob(Path::new(file), 64, "E_SIGNATURE")?;
    owner::verify(key, msg.as_bytes(), &sig)?;
    Ok(format!("sig.{}.{}", hex(key), hex(&sig)))
}
