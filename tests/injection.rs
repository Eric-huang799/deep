//! Text values are data, never code. A hostile output string must round-trip
//! through workspace state, generated dependency code and JSON receipts without
//! becoming a function, and a code-looking argument must come back unchanged.
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let tmp = std::env::var_os("DEEP_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        fs::create_dir_all(&tmp).unwrap();
        let root = tmp.canonicalize().unwrap().join(format!(
            "deep-injection-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn write(&self, path: &str, text: &str) {
        let p = self.0.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }
    fn output(&self, args: &[&str]) -> (bool, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_deep"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        (out.status.success(), String::from_utf8(out.stdout).unwrap())
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// The decoded text: `a"b\c`, a newline, then code-shaped text and a comment.
const PAYLOAD: &str = "a\"b\\c\ne); } fn pwned() -> i64 { return 999; } //";
// The same value as it appears inside a Deep string literal.
const PAYLOAD_IN_DEEP: &str = r#"a\"b\\c\ne); } fn pwned() -> i64 { return 999; } //"#;

#[test]
fn hostile_text_output_cannot_inject_a_function() {
    let f = Fixture::new();
    f.write(
        "deep.ws",
        "record Note@1 text:Text\n\
         package src\npackage root src\n\
         output src note:Note@1\nroot root\n",
    );
    f.write(
        "packages/src/app.deep",
        format!(
            "mod app;\nrecord Note {{ text: Text }}\n\
             fn note() -> Note {{ return Note(\"{PAYLOAD_IN_DEEP}\"); }}\n\
             fn main() -> i64 {{ return 1; }}\n"
        )
        .as_str(),
    );
    f.write(
        "packages/src/checks.deep",
        "mod checks;\nfn test_note() -> bool { return app.note().text.len > 0; }\n",
    );
    f.write(
        "packages/root/app.deep",
        "mod app;\nfn main() -> i64 { return deps.src__note().text.len; }\n",
    );
    f.write(
        "packages/root/checks.deep",
        "mod checks;\nfn test_note() -> bool { return deps.src__note().text.len > 0; }\n",
    );
    let (success, raw) = f.output(&["--compact", "ws", "init", ".", "v0"]);
    assert!(success, "{raw}");
    // Seven functions are the real ones; the code-shaped tail must add none.
    assert!(raw.contains("\"functions\":7"), "{raw}");
    assert!(
        raw.contains("\"note\":{\"text\":\"a\\\"b\\\\c\\u000ae); } fn pwned() -> i64 { return 999; } //\"}"),
        "{raw}"
    );
    assert!(raw.contains("\"value\":48"), "{raw}");
    // The code-shaped tail must not have become a callable function.
    let (success, raw) = f.output(&["--compact", "ws", "invoke", ".", "v0", "root.deps.pwned"]);
    assert!(!success, "{raw}");
    assert!(raw.contains("E_UNAUTHORIZED_CALL"), "{raw}");
    let (success, raw) = f.output(&["--compact", "ws", "invoke", ".", "v0", "src.app.pwned"]);
    assert!(!success, "{raw}");
    assert!(raw.contains("E_UNAUTHORIZED_CALL"), "{raw}");
    // The real function still returns exactly the payload's scalar length.
    let (success, raw) = f.output(&["--compact", "ws", "invoke", ".", "v0", "root.app.main"]);
    assert!(success, "{raw}");
    assert!(raw.contains("\"value\":48"), "{raw}");
}

#[test]
fn a_code_shaped_call_argument_round_trips_as_data() {
    let f = Fixture::new();
    f.write(
        "text.deep",
        "mod text;\nfn id(s: Text) -> Text { return s; }\n\
         fn main() -> i64 { return 1; }\n",
    );
    let arg = format!("text:{PAYLOAD}");
    let (success, raw) = f.output(&["--compact", "call", "text.deep", "id", &arg]);
    assert!(success, "{raw}");
    assert!(
        raw.contains(
            "\"value\":\"a\\\"b\\\\c\\u000ae); } fn pwned() -> i64 { return 999; } //\""
        ),
        "{raw}"
    );
    assert!(!raw.contains("\"pwned\":"), "{raw}");
}
