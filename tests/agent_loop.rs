//! A warm workspace session accepts `--compact`/`--full`/`--select` per line,
//! so one process can serve many narrow Agent calls without state drift.
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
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
            "deep-session-{}-{}",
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
    fn two_packages() -> Self {
        let f = Self::new();
        f.write(
            "deep.ws",
            "record Item@1 sku:Text count:I64\n\
             package src\npackage root src\n\
             output src item:Item@1\noutput root total:I64\nroot root\n",
        );
        f.write(
            "packages/src/app.deep",
            "module app;\n\
             record Item { sku: Text, count: I64 }\n\
             fn item() -> Item { return Item(\"bolt\", 4); }\n\
             fn main() -> I64 { return 2; }\n",
        );
        f.write(
            "packages/src/checks.deep",
            "module checks;\nfn test_item() -> Bool { return app.item().count == 4; }\n",
        );
        f.write(
            "packages/root/app.deep",
            "module app;\nfn total() -> I64 { return 5; }\nfn main() -> I64 { return deps.src__item().count; }\n",
        );
        f.write(
            "packages/root/checks.deep",
            "module checks;\nfn test_dep() -> Bool { return deps.src__item().sku == \"bolt\"; }\n",
        );
        f
    }
    fn init(&self) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_deep"))
            .current_dir(&self.0)
            .args(["--compact", "ws", "init", ".", "v0"])
            .output()
            .unwrap();
        let raw = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{raw}");
        raw
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn session_select_projects_one_line_without_changing_the_release() {
    let f = Fixture::two_packages();
    let created = f.init();
    let state = created
        .split("\"state\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_string();
    let mut child = Command::new(env!("CARGO_BIN_EXE_deep"))
        .current_dir(&f.0)
        .args(["--compact", "ws", "serve", "."])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        stdin
            .write_all(
                b"--compact --select src status\n\
                  --compact status\n\
                  --select nope status\n\
                  --full --select src status\n\
                  quit\n",
            )
            .unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let lines: Vec<String> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(lines.len(), 5, "{lines:?}");
    // Line 1: only the selected package appears in outputs.
    assert!(lines[0].contains(r#""outputs":{"src":"#), "{}", lines[0]);
    assert!(!lines[0].contains(r#""root""#), "{}", lines[0]);
    // Line 2: no selection means all outputs again.
    assert!(lines[1].contains(r#""outputs":{"root""#), "{}", lines[1]);
    assert!(lines[1].contains(r#""src":"#), "{}", lines[1]);
    // Line 3: an unknown package is refused and does not leak into later lines.
    assert!(lines[2].contains(r#""ok":false"#), "{}", lines[2]);
    assert!(lines[2].contains("E_GRAPH"), "{}", lines[2]);
    // Line 4: --full and a per-line selection compose.
    assert!(lines[3].contains(r#""ok":true"#), "{}", lines[3]);
    assert!(lines[3].contains(r#""outputs":{"src":"#), "{}", lines[3]);
    assert!(!lines[3].contains(r#""root""#), "{}", lines[3]);
    // --full restores the detail that --compact trimmed.
    assert!(lines[3].len() > lines[0].len(), "{} {}", lines[3], lines[0]);
    assert!(lines[4].contains(r#""session":"closed""#), "{}", lines[4]);
    // Status never publishes, so the state digest is unchanged.
    let after = Command::new(env!("CARGO_BIN_EXE_deep"))
        .current_dir(&f.0)
        .args(["--compact", "ws", "status", "."])
        .output()
        .unwrap();
    let raw = String::from_utf8(after.stdout).unwrap();
    assert!(raw.contains(&format!("\"state\":\"{state}\"")), "{raw}");
}
