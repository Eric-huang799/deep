//! Each command launches a new controller and a new restricted worker. An
//! empty compiled list therefore cannot be explained by in-process reuse.
use std::{fs, path::PathBuf, process::Command};

struct Lab(PathBuf);
impl Lab {
    fn new() -> Self {
        let root = std::env::var_os("DEEP_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        fs::create_dir_all(&root).unwrap();
        let dir = root.join(format!("deep-cache-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.join("project")).unwrap();
        Self(dir)
    }
    fn invoke(&self, args: &[&str], ok: bool) -> String {
        let reply = Command::new(env!("CARGO_BIN_EXE_deep"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        let text = String::from_utf8(reply.stdout).unwrap();
        assert_eq!(reply.status.success(), ok, "{args:?}: {text}");
        assert_eq!(text.lines().count(), 1, "{args:?}: {text}");
        text
    }
    fn write(&self, file: &str, body: &str) {
        fs::write(self.0.join(file), body).unwrap();
    }
    fn entries(&self) -> Vec<PathBuf> {
        fs::read_dir(self.0.join("project/.deep/cache"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "dpc"))
            .collect()
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn app(value: i64, comment: &str) -> String {
    format!(
        "module app; fn first()->I64 {{ return {value}; }}
{comment}
fn apply(x:I64)->I64 requires x>=0; ensures result>=x; {{
    var i=0; while i<x {{ i=i+1; }} assert i==x; return i+1;
}}
fn main()->I64 {{ return apply(first()); }}"
    )
}
fn complete(text: &str) {
    assert!(text.contains(r#""compiled":[]"#), "{text}");
    assert!(text.contains(r#""bytecode_hits":4"#), "{text}");
    assert!(text.contains(r#""bytecode_compiled":0"#), "{text}");
    assert!(text.contains(r#""backend":"verify""#), "{text}");
    assert!(text.contains(r#""tests":["checks.test_ok"]"#), "{text}");
    assert!(text.contains(r#""value":2"#), "{text}");
}

#[test]
fn persists_checked_code_retests_repairs_and_rolls_back() {
    let lab = Lab::new();
    lab.write("project/app.deep", &app(1, ""));
    lab.write(
        "project/checks.deep",
        "module checks; fn test_ok()->Bool { return app.main() < 5; }",
    );
    lab.invoke(&["init", "project", "1.0.0"], true);
    let entries = lab.entries();
    assert_eq!(entries.len(), 2, "one encrypted entry per module");
    complete(&lab.invoke(&["run", "project"], true));
    // Moving another valid entry to this key or truncating the original
    // must force a real rebuild. A subsequent clean process reuses repairs.
    assert!(fs::metadata(&entries[0]).unwrap().len() > 64);
    fs::copy(&entries[0], &entries[1]).unwrap();
    fs::write(&entries[0], b"truncated").unwrap();
    let rebuilt = lab.invoke(&["run", "project"], true);
    assert!(
        rebuilt.contains(r#""compiled":["app.apply","app.first","app.main","checks.test_ok"]"#),
        "{rebuilt}"
    );
    complete(&lab.invoke(&["run", "project"], true));
    // A single changed body and a shifted location in a sibling function.
    lab.write("app.deep", &app(2, "// header\n// second line"));
    let edit = lab.invoke(&["commit", "project", "1.0.0", "1.0.1", "app.deep"], true);
    assert!(edit.contains(r#""compiled":["app.first"]"#), "{edit}");
    assert!(edit.contains(r#""value":3"#), "{edit}");
    assert!(edit.contains(r#""bytecode_hits":3"#), "{edit}");
    assert!(edit.contains(r#""bytecode_compiled":1"#), "{edit}");
    assert!(lab
        .invoke(&["audit", "project"], true)
        .contains(r#""evidence_match":true"#));
    // Reused contracts report the new line and the current invocation.
    lab.write("app.deep", &app(-1, "// line 2\n// line 3\n// line 4"));
    let failed = lab.invoke(&["commit", "project", "1.0.1", "1.0.2", "app.deep"], false);
    for expected in ["E_REQUIRES", r#""line":5"#, r#""args":[-1]"#] {
        assert!(failed.contains(expected), "{failed}");
    }
    // Imported signatures are unchanged. This still must run the frozen tests.
    lab.write("app.deep", &app(8, ""));
    assert!(lab
        .invoke(&["commit", "project", "1.0.1", "1.0.2", "app.deep"], false)
        .contains("E_TEST"));
    assert_eq!(
        lab.entries().len(),
        3,
        "failed validation exported bytecode"
    );
    lab.invoke(
        &["rollback", "project", "1.0.1", "1.0.2", "1.0.0", "app"],
        true,
    );
    complete(&lab.invoke(&["run", "project"], true));
}
