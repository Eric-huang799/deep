//! Exercise ordinary repositories through separate CLI processes. Both target
//! functions share a source line so a line-based merge would be too strict.
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Barrier,
    },
};

struct Lab(PathBuf);

impl Lab {
    fn new() -> Self {
        static SERIAL: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::var_os("DEEP_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        fs::create_dir_all(&root).unwrap();
        let path = root.canonicalize().unwrap().join(format!(
            "deep-merge-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let lab = Self(path);
        for (name, text) in [
            (
                "app.deep",
                "module app; fn main()->Pair {return native.pair(fees.front(),fees.back());}",
            ),
            (
                "fees.deep",
                "module fees; fn front()->I64 {return 2;} fn back()->I64 {return 3;}",
            ),
            (
                "checks.deep",
                "module checks; fn test_total()->Bool {return fees.front()+fees.back()<=12;}",
            ),
            ("a.body", "{return 7;}"),
            ("b.body", "{return 5;}"),
            ("other.body", "{return 4;}"),
            ("costly.body", "{return 8;}"),
            ("invalid.body", "{return 1;} fn forged()->I64{return 0;}"),
        ] {
            fs::write(lab.0.join(name), text).unwrap();
        }
        lab.ok(&["init", ".", "v1"]);
        lab.value("v1", 2, 3);
        lab
    }

    fn invoke(&self, args: &[&str]) -> (bool, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_deep"))
            .current_dir(&self.0)
            .arg("--compact")
            .args(args)
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let success = out.status.success();
        assert_eq!(text.lines().count(), 1, "{args:?} {text}");
        assert!(text.starts_with(&format!(r#"{{"ok":{success},"#)), "{text}");
        (success, text)
    }

    fn ok(&self, args: &[&str]) -> String {
        let (ok, text) = self.invoke(args);
        assert!(ok, "{args:?} {text}");
        text
    }

    fn race(&self, target_b: &str) -> ((bool, String), (bool, String)) {
        let gate = Barrier::new(2);
        let writer = |label, target, patch| {
            gate.wait();
            self.invoke(&["merge", ".", "v1", label, target, patch])
        };
        std::thread::scope(|scope| {
            let a = scope.spawn(|| writer("a", "fees.front", "a.body"));
            let b = scope.spawn(|| writer("b", target_b, "b.body"));
            (a.join().unwrap(), b.join().unwrap())
        })
    }

    fn value(&self, v: &str, front: i64, back: i64) {
        let reply = self.ok(&["run", ".", v]);
        assert!(
            reply.contains(&format!(r#""value":{{"first":{front},"second":{back}}}"#)),
            "{reply}"
        );
        assert!(reply.contains(r#""backend":"verify""#), "{reply}");
    }

    fn reject(&self, args: &[&str], code: &str) {
        let head = self.0.join(".deep/HEAD");
        let id = fs::read(&head).unwrap();
        let log = self.ok(&["log", "."]);
        let (ok, reply) = self.invoke(args);
        assert!(!ok, "{args:?} {reply}");
        assert!(
            reply.contains(&format!(r#""code":"{code}""#)),
            "{args:?} {reply}"
        );
        assert_eq!(fs::read(&head).unwrap(), id, "{args:?} advanced HEAD");
        assert_eq!(self.ok(&["log", "."]), log, "{args:?} changed history");
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn merge_can_rebase_disjoint_functions_but_patch_stays_strict() {
    let lab = Lab::new();
    let first = lab.ok(&["merge", ".", "v1", "v2", "fees.front", "a.body"]);
    assert!(first.contains(r#""rebased":false"#), "{first}");
    lab.reject(
        &["patch", ".", "v1", "v3", "fees.back", "b.body"],
        "E_STALE",
    );
    lab.reject(
        &["merge", ".", "v1", "v3", "fees.front", "other.body"],
        "E_CONFLICT",
    );
    lab.reject(
        &["merge", ".", "v1", "v3", "checks.test_total", "b.body"],
        "E_FROZEN",
    );
    lab.reject(
        &["merge", ".", "v1", "v3", "fees.back", "invalid.body"],
        "E_PATCH",
    );
    let second = lab.ok(&["merge", ".", "v1", "v3", "fees.back", "b.body"]);
    assert!(second.contains(r#""rebased":true"#), "{second}");
    lab.value("v1", 2, 3);
    lab.value("v2", 7, 3);
    lab.value("v3", 7, 5);
    lab.ok(&["patch", ".", "v3", "v4", "fees.back", "other.body"]);
    lab.value("v4", 7, 4);
}

#[test]
fn merge_revalidates_the_actual_combination_before_publication() {
    let lab = Lab::new();
    // Both edits in isolation pass the owner's test. Their sum would be 15.
    lab.ok(&["try-patch", ".", "v1", "fees.back", "costly.body"]);
    lab.ok(&["patch", ".", "v1", "v2", "fees.front", "a.body"]);
    lab.reject(
        &["merge", ".", "v1", "v3", "fees.back", "costly.body"],
        "E_TEST",
    );
    lab.value("v2", 7, 3);
    lab.ok(&["merge", ".", "v1", "v3", "fees.back", "b.body"]);
    lab.value("v3", 7, 5);
}

#[test]
fn concurrent_cli_merges_keep_both_disjoint_edits() {
    let lab = Lab::new();
    let ((ok_a, a), (ok_b, b)) = lab.race("fees.back");
    assert!(ok_a && ok_b, "{a} {b}");
    let second_is_a = a.contains(r#""rebased":true"#);
    assert_ne!(second_is_a, b.contains(r#""rebased":true"#), "{a} {b}");
    if second_is_a {
        lab.value("b", 2, 5);
        lab.value("a", 7, 5);
    } else {
        lab.value("a", 7, 3);
        lab.value("b", 7, 5);
    }
    let info = lab.ok(&["index-info", ".", "--full"]);
    assert!(info.contains(r#""version_count":3"#), "{info}");
}

#[test]
fn concurrent_edits_to_one_function_have_only_one_winner() {
    let lab = Lab::new();
    let ((ok_a, a), (ok_b, b)) = lab.race("fees.front");
    assert_ne!(ok_a, ok_b, "{a} {b}");
    let (winner, loser, label, front) = if ok_a { (a, b, "a", 7) } else { (b, a, "b", 5) };
    assert!(winner.contains(r#""rebased":false"#), "{winner}");
    assert!(loser.contains(r#""code":"E_CONFLICT""#), "{loser}");
    let info = lab.ok(&["index-info", ".", "--full"]);
    assert!(info.contains(r#""version_count":2"#), "{info}");
    assert!(info.contains(&format!(r#""head":"{label}""#)), "{info}");
    lab.value(label, front, 3);
}
