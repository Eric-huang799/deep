//! Exercise function-body edits through the public CLI and exported snapshots.
use std::{fs, path::PathBuf, process::Command};

struct Project(PathBuf);

impl Project {
    fn create() -> Self {
        let root = std::env::var_os("DEEP_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join(format!("deep-patch-{}", std::process::id()));
        fs::create_dir_all(root.parent().unwrap()).unwrap();
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn run(&self, args: &[&str], expected: &str, ok: bool) {
        let out = Command::new(env!("CARGO_BIN_EXE_deep"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        let json = String::from_utf8(out.stdout).unwrap();
        assert_eq!(json.lines().count(), 1, "{args:?} {json}");
        assert_eq!(out.status.success(), ok, "{args:?} {json}");
        assert!(json.contains(expected), "{args:?} {json}");
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        // Only remove the unique temporary project created by this test.
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn edit_preview_publish_and_revisit_one_body() {
    let p = Project::create();
    let old = "{ return 1; }";
    let new = "{ return 2; }";
    let original = format!(
        "\u{feff}module app; // 注释 {{ }}\r\nfn get() -> I64 ensures result > 0; {old}\r\n\
         fn main() -> I64 {{ return get() + 10; }}\r\n"
    );
    fs::write(p.0.join("app.deep"), &original).unwrap();
    fs::write(
        p.0.join("checks.deep"),
        "module checks; fn test_limit() -> Bool { return app.main() <= 12; }",
    )
    .unwrap();
    p.run(&["init", ".", "v1"], "\"value\":11", true);
    let patch = p.0.join("edit.body");
    let publish = ["patch", ".", "v1", "v2", "app.get", "edit.body"];
    for (body, code) in [
        ("{ return 2; } fn other() -> I64 { return 0; }", "E_PATCH"),
        ("{ return 0; }", "E_ENSURES"),
        ("{ return 3; }", "E_TEST"),
    ] {
        fs::write(&patch, body).unwrap();
        p.run(&publish, code, false);
    }
    fs::write(&patch, format!("\u{feff}{new}\r\n")).unwrap();
    p.run(
        &["patch", ".", "v1", "v2", "checks.test_limit", "edit.body"],
        "E_FROZEN",
        false,
    );
    p.run(
        &[
            "--backend",
            "vm",
            "patch",
            ".",
            "v1",
            "v2",
            "app.get",
            "edit.body",
        ],
        "E_POLICY",
        false,
    );
    p.run(
        &["try-patch", ".", "v1", "app.get", "edit.body"],
        "\"value\":12",
        true,
    );
    p.run(&["run", "."], "\"value\":11", true);
    p.run(&publish, "\"value\":12", true);
    p.run(
        &["body", ".", "app.get"],
        &format!("\"body\":\"{new}\""),
        true,
    );
    p.run(
        &["body", ".", "app.get", "v1"],
        &format!("\"body\":\"{old}\""),
        true,
    );
    p.run(&publish, "E_STALE", false);
    p.run(&["export", ".", "v2", "snapshot"], "\"ok\":true", true);
    assert_eq!(
        fs::read_to_string(p.0.join("snapshot/app.deep")).unwrap(),
        original.replace(old, new)
    );
    assert_eq!(fs::read_to_string(p.0.join("app.deep")).unwrap(), original);
}
