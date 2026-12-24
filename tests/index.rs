//! Open a real project after packing, appending, corrupting and repairing a tip.
use std::{fs, path::PathBuf, process::Command};

struct Project(PathBuf);
impl Project {
    fn new() -> Self {
        let root = std::env::var_os("DEEP_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        fs::create_dir_all(&root).unwrap();
        let dir = root
            .canonicalize()
            .unwrap()
            .join(format!("deep-index-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let p = Self(dir);
        fs::write(
            p.0.join("app.deep"),
            "module app; fn main()->I64 { return 1; }",
        )
        .unwrap();
        fs::write(
            p.0.join("checks.deep"),
            "module checks; fn test_positive()->Bool {return app.main()>0;}",
        )
        .unwrap();
        fs::write(p.0.join("patch.body"), "{ return 2; }").unwrap();
        p.cli(&["init", ".", "v1"], true);
        p
    }
    fn cli(&self, args: &[&str], success: bool) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_deep"))
            .current_dir(&self.0)
            .arg("--compact")
            .args(args)
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert_eq!(out.status.success(), success, "{args:?} {text}");
        assert_eq!(text.lines().count(), 1);
        assert!(text.contains(&format!(r#""ok":{success}"#)), "{text}");
        text
    }
    fn count(&self, indexed: usize, loose: usize) {
        let reply = self.cli(&["index-info", "."], true);
        for (field, count) in [
            ("indexed", indexed),
            ("loose", loose),
            ("version_count", indexed + loose),
        ] {
            assert!(reply.contains(&format!(r#""{field}":{count}"#)), "{reply}");
        }
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn checkpoint_is_a_derivative_and_full_replay_does_not_trust_it() {
    let p = Project::new();
    let base = p.0.join(".deep");
    let first = fs::read_to_string(base.join("HEAD")).unwrap();
    p.count(0, 1);
    assert!(p
        .cli(&["checkpoint", "."], true)
        .contains(r#""written":true"#));
    p.count(1, 0);
    p.cli(&["patch", ".", "v1", "v2", "app.main", "patch.body"], true);
    p.count(1, 1);
    let head = fs::read_to_string(base.join("HEAD")).unwrap();
    let log = p.cli(&["log", "."], true);
    p.cli(&["checkpoint", "."], true);
    p.count(2, 0);
    let pack = base.join("index-v1").join(format!("{head}.dhi"));
    let bytes = fs::read(&pack).unwrap();
    fs::write(&pack, &bytes[..bytes.len() - 1]).unwrap();
    // A failed pack switches the rest of this open to loose reads.
    p.count(0, 2);
    assert_eq!(log, p.cli(&["log", "."], true));
    p.cli(&["checkpoint", "."], true);
    assert_eq!(bytes, fs::read(&pack).unwrap());
    p.count(2, 0);
    assert!(p
        .cli(&["index-info", ".", "--full"], true)
        .contains(r#""loose":2"#));
    assert!(p.cli(&["run", ".", "v1"], true).contains(r#""value":1"#));
    assert!(p.cli(&["run", "."], true).contains(r#""value":2"#));
    // An intact pack must never mask damage during a full replay or rebuild.
    fs::write(base.join("objects").join(&first), b"corrupt").unwrap();
    for args in [&["index-info", ".", "--full"][..], &["checkpoint", "."]] {
        assert!(p.cli(args, false).contains("E_INTEGRITY"));
    }
    assert_eq!(head, fs::read_to_string(base.join("HEAD")).unwrap());
}
