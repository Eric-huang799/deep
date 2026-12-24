//! Offline tests use a public fixture only. experiment/ws_owner.ps1 exercises
//! valid signatures, delegation, revocation, signed history and migration.
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Lab(PathBuf);
impl Lab {
    fn new() -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let temp = std::env::var_os("DEEP_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        fs::create_dir_all(&temp).unwrap();
        let path = temp.canonicalize().unwrap().join(format!(
            "ws-owner-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let lab = Self(path);
        let public = "45435331200000005733f9389787832d5d6ac4dbc9dbd9e7c1ff459f6459e3510b6e0b508c57043e1339257f9f0f94eeda2d6094ac1278593878088fb9bf10cdfd9b48e291d8e9c5";
        let key = (0..public.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&public[i..i + 2], 16).unwrap())
            .collect::<Vec<_>>();
        lab.put("owner.pub", &key);
        lab.put("bad.pub", &[0u8; 72]);
        lab.put("bad.sig", &[0u8; 64]);
        lab.put("deep.ws", "package base\npackage out base\nroot out\n");
        for (pkg, value, check) in [
            ("base", "4", "app.main()>0"),
            ("out", "deps.base()*2", "app.main()<=10"),
        ] {
            fs::create_dir_all(lab.0.join("packages").join(pkg)).unwrap();
            lab.put(
                &format!("packages/{pkg}/app.deep"),
                format!("module app; fn main()->I64{{ return {value}; }}"),
            );
            lab.put(
                &format!("packages/{pkg}/checks.deep"),
                format!("module checks; fn test_range()->Bool{{ return {check}; }}"),
            );
        }
        lab.put("good.body", "{return 5;}");
        lab.put("bad.body", "{return 6;}");
        lab.put("one.plan", "base.app.main good.body\n");
        lab
    }
    fn put(&self, name: &str, bytes: impl AsRef<[u8]>) {
        fs::write(self.0.join(name), bytes).unwrap();
    }
    fn call(&self, args: &str, err: Option<&str>) -> String {
        let head = self.0.join(".deep-work/HEAD");
        let before = fs::read(&head).ok();
        let result = Command::new(env!("CARGO_BIN_EXE_deep"))
            .current_dir(&self.0)
            .arg("ws")
            .args(args.split_ascii_whitespace())
            .output()
            .unwrap();
        let out = String::from_utf8(result.stdout).unwrap();
        assert_eq!(out.lines().count(), 1, "{args} {out}");
        assert_eq!(result.status.success(), err.is_none(), "{args} {out}");
        if let Some(code) = err {
            assert!(out.contains(code), "{args} {out}");
        }
        if err.is_some() || args.starts_with("propose ") {
            assert_eq!(before, fs::read(head).ok(), "{args} changed HEAD");
        }
        out
    }
    fn owned(&self) {
        assert!(self
            .call("init . start --owner owner.pub", None)
            .contains("\"workspace_id\""));
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn enrollment_is_explicit_and_cannot_be_replaced() {
    let lab = Lab::new();
    lab.call("init . start --owner bad.pub", Some("E_OWNER"));
    lab.call("init . start", None);
    assert!(lab
        .call("policy .", None)
        .contains("\"requires_signature\":false"));
    lab.call("init . other --owner owner.pub", Some("E_EXISTS"));
    lab.call("upgrade . start other --owner owner.pub", Some("E_POLICY"));
    lab.call(
        "propose . owner.pub not-written.txt patch start next base.app.main good.body",
        Some("E_OWNER"),
    );
    assert!(!lab.0.join("not-written.txt").exists());
    assert!(lab
        .call("patch . start next base.app.main good.body", None)
        .contains("\"value\":10,"));
}

#[test]
fn all_publishing_entries_require_approval() {
    let lab = Lab::new();
    lab.owned();
    for op in [
        "patch . start new base.app.main good.body",
        "merge . start new base.app.main good.body",
        "batch . start new one.plan",
        "replace . start new base.app packages/base/app.deep",
        "rollback . start new start",
        "rollback . start new start base.app.main",
        "upgrade . start new --owner owner.pub",
    ] {
        lab.call(op, Some("E_OWNER"));
    }
    lab.call(
        "propose . owner.pub bad.txt grant start next base owner.pub",
        Some("E_SCOPE"),
    );
    lab.call(
        "propose . owner.pub bad.txt patch start next base.app.main bad.body",
        Some("E_TEST"),
    );
    lab.call(
        "propose . owner.pub bad.txt patch start next base.checks.test_range good.body",
        Some("E_FROZEN"),
    );
    assert!(!lab.0.join("bad.txt").exists());
    assert!(lab
        .call("policy .", None)
        .contains("\"verified_signatures\":0"));
}

#[test]
fn unsigned_proposal_is_repeatable_but_cannot_be_published() {
    let lab = Lab::new();
    lab.owned();
    let cmd = "patch start next base.app.main good.body";
    let r = lab.call(&format!("propose . owner.pub a.txt {cmd}"), None);
    assert!(r.contains("\"published\":false") && r.contains("\"verified\":2,"));
    lab.call(&format!("propose . owner.pub b.txt {cmd}"), None);
    let msg = fs::read_to_string(lab.0.join("a.txt")).unwrap();
    assert_eq!(msg, fs::read_to_string(lab.0.join("b.txt")).unwrap());
    assert!(msg.contains("target base.app.main\n") && msg.contains("source base "));
    lab.call(&format!("propose . owner.pub a.txt {cmd}"), Some("E_IO"));
    lab.call(
        &format!("apply . owner.pub bad.sig {cmd}"),
        Some("E_SIGNATURE"),
    );
    lab.call(
        "apply . owner.pub bad.sig batch start next one.plan",
        Some("E_SIGNATURE"),
    );
    assert!(lab
        .call("audit .", None)
        .contains("\"evidence_match\":true"));
}

#[test]
fn identical_owned_projects_have_distinct_approval_domains() {
    let a = Lab::new();
    let b = Lab::new();
    for lab in [&a, &b] {
        lab.owned();
        lab.call(
            "propose . owner.pub patch.txt patch start next base.app.main good.body",
            None,
        );
    }
    assert_ne!(
        fs::read(a.0.join("patch.txt")).unwrap(),
        fs::read(b.0.join("patch.txt")).unwrap()
    );
}
