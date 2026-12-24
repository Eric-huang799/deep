//! Only public CLI operations. Each test uses a unique, initially empty project.
use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Lab(PathBuf);

impl Lab {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let parent = std::env::var_os("DEEP_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        fs::create_dir_all(&parent).unwrap();
        let root = parent.canonicalize().unwrap().join(format!(
            "deep-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn write(&self, path: &str, src: &str) {
        fs::write(self.0.join(path), src).unwrap();
    }

    fn start(&self, args: &[&str]) -> Child {
        Command::new(env!("CARGO_BIN_EXE_deep"))
            .args(args)
            .current_dir(&self.0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }

    fn expect(&self, args: &[&str], success: bool) -> String {
        let (ok, reply) = finish(self.start(args));
        assert_eq!(ok, success, "{args:?}: {reply}");
        reply
    }

    fn value(&self, target: &str, version: Option<&str>, expected: i64) {
        let mut args = vec!["run", target];
        args.extend(version);
        let reply = self.expect(&args, true);
        assert_eq!(scalar(&reply, "value"), expected.to_string(), "{reply}");
    }

    // The unused helper lets us change a public signature without a call-site error.
    fn project() -> Self {
        let lab = Self::new();
        fs::create_dir(lab.0.join("project")).unwrap();
        lab.write(
            "project/app.deep",
            "module app; fn main() -> I64 { return front.get() + back.get(); }",
        );
        lab.write("project/front.deep", &front(100));
        lab.write("project/back.deep", &back(3));
        lab.write(
            "project/checks.deep",
            "module checks; fn test_ok() -> Bool { return app.main() > 0; }",
        );
        lab.expect(&["init", "project", "1.2.1"], true);
        lab.value("project", None, 103);
        lab
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        // This directory was exclusively created by Lab::new.
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn front(n: i64) -> String {
    format!("module front; fn get() -> I64 ensures result >= 0; {{ return {n}; }}")
}

fn back(n: i64) -> String {
    format!("module back; fn get() -> I64 {{ return {n}; }} fn spare() -> I64 {{ return 0; }}")
}

// Extract only primitive fields from these fixed CLI responses.
fn scalar<'a>(reply: &'a str, field: &str) -> &'a str {
    let (_, rest) = reply
        .split_once(&format!("\"{field}\""))
        .unwrap_or_else(|| panic!("missing {field} in {reply}"));
    rest.trim_start()
        .strip_prefix(':')
        .unwrap()
        .split([',', '}'])
        .next()
        .unwrap()
        .trim()
}

fn finish(child: Child) -> (bool, String) {
    let output = child.wait_with_output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(text.lines().count(), 1, "stdout={text:?} stderr={err:?}");
    let reply = text.trim();
    assert!(reply.starts_with('{') && reply.ends_with('}'), "{reply}");
    let ok = output.status.success();
    assert_eq!(scalar(reply, "ok"), ok.to_string(), "{reply} {err}");
    (ok, text)
}

#[test]
fn standalone_program_and_rejected_code() {
    let lab = Lab::new();
    lab.write(
        "math.deep",
        r#"
        module math;
        fn twice(n: I64) -> I64 requires n >= 0; ensures result == n * 2; {
            return n + n;
        }
        fn main() -> I64 {
            var i = 0;
            while i < 21 { i = i + 1; }
            assert i == 21;
            return twice(i);
        }
    "#,
    );
    lab.value("math.deep", None, 42);
    lab.write(
        "math.deep",
        r#"
        module math;
        fn main() -> I64 {
            let a = native.f32x4(0, 1, 2, 3);
            let b = native.f32x4(5, 6, 7, 8);
            return native.lane(native.vector_add_f32(a, b), 2);
        }
    "#,
    );
    lab.value("math.deep", None, 9);
    for body in [
        "let x = 0; x = 1; return x;",
        "return false;",
        "return 1 / 0;",
        "return fs.read(0);",
        "return native.unknown(0);",
        "while true { } return 0;",
        "assert false; return 1;",
    ] {
        lab.write(
            "math.deep",
            &format!("module math; fn main() -> I64 {{ {body} }}"),
        );
        lab.expect(&["run", "math.deep"], false);
    }
}

#[test]
fn a_project_cannot_start_without_passing_owner_checks() {
    let lab = Lab::new();
    fs::create_dir(lab.0.join("project")).unwrap();
    lab.write(
        "project/app.deep",
        "module app; fn main() -> I64 { return 4; }",
    );
    lab.expect(&["init", "project", "1.0.0"], false);
    lab.write(
        "project/checks.deep",
        "module checks; fn test_ok() -> Bool { return false; }",
    );
    lab.expect(&["init", "project", "1.0.0"], false);
    lab.expect(&["run", "project"], false);
    lab.write(
        "project/checks.deep",
        "module checks; fn test_ok() -> Bool { return app.main() == 4; }",
    );
    lab.expect(&["init", "project", "1.0.0"], true);
    lab.value("project", None, 4);
}

#[test]
fn successive_fixes_selective_and_whole_rollback_then_export() {
    let lab = Lab::project();
    lab.write("front.deep", &front(200));
    lab.write("back.deep", &back(7));
    lab.expect(&["commit", "project", "1.2.1", "1.2.2", "front.deep"], true);
    lab.value("project", None, 203);
    lab.expect(&["commit", "project", "1.2.2", "1.2.3", "back.deep"], true);
    lab.value("project", None, 207);
    lab.expect(
        &["rollback", "project", "1.2.3", "1.2.4", "1.2.1", "front"],
        true,
    );
    lab.value("project", None, 107);
    lab.expect(&["rollback", "project", "1.2.4", "1.2.5", "1.2.2"], true);
    lab.value("project", None, 203);

    let log = lab.expect(&["log", "project"], true);
    for (version, value) in [
        ("1.2.1", 103),
        ("1.2.2", 203),
        ("1.2.3", 207),
        ("1.2.4", 107),
        ("1.2.5", 203),
    ] {
        assert!(log.contains(version), "{log}");
        lab.value("project", Some(version), value);
    }
    lab.expect(&["export", "project", "1.2.4", "copy"], true);
    lab.expect(&["init", "copy", "2.0.0"], true);
    lab.value("copy", None, 107);
    lab.value("project", None, 203);
}

#[test]
fn rejected_candidates_do_not_publish_or_consume_a_version() {
    let lab = Lab::project();
    for (path, src) in [
        (
            "checks.deep",
            "module checks; fn test_ok() -> Bool { return true; }".into(),
        ),
        ("back.deep", back(3).replace("spare()", "spare(x: I64)")),
        ("front.deep", front(200).replace("result >= 0", "true")),
        ("front.deep", front(-1)), // Fails a postcondition even though the total is positive.
        ("front.deep", front(200).replace("200", "false")),
        ("front.deep", "module front; fn get(".into()),
    ] {
        lab.write(path, &src);
        lab.expect(&["commit", "project", "1.2.1", "1.2.2", path], false);
        lab.value("project", None, 103);
        lab.expect(&["run", "project", "1.2.2"], false);
    }

    // Each change alone passes checks, but their combination violates test_ok.
    lab.write("front.deep", &front(1));
    lab.write("back.deep", &back(-80));
    lab.expect(
        &[
            "commit",
            "project",
            "1.2.1",
            "1.2.2",
            "front.deep",
            "back.deep",
        ],
        false,
    );
    lab.value("project", None, 103);
    lab.expect(&["commit", "project", "1.2.1", "1.2.2", "front.deep"], true);
    lab.value("project", None, 4);
}

#[test]
fn stale_base_and_incompatible_rollback_are_rejected() {
    let lab = Lab::project();
    lab.write("front.deep", &front(200));
    lab.write("back.deep", &back(7));
    lab.expect(&["commit", "project", "1.2.1", "1.2.2", "front.deep"], true);
    // This patch would pass against either snapshot, but its base is stale.
    lab.expect(&["commit", "project", "1.2.1", "1.2.3", "back.deep"], false);
    lab.expect(&["rollback", "project", "1.2.1", "1.2.3", "1.2.1"], false);
    lab.expect(&["commit", "project", "1.2.2", "1.2.1", "back.deep"], false);
    lab.value("project", None, 203);
    lab.write("back.deep", &back(-150));
    lab.expect(&["commit", "project", "1.2.2", "1.2.3", "back.deep"], true);
    lab.value("project", None, 50);
    // Replacing the front alone would now produce -50.
    lab.expect(
        &["rollback", "project", "1.2.3", "1.2.4", "1.2.1", "front"],
        false,
    );
    lab.expect(&["run", "project", "1.2.4"], false);
    lab.value("project", None, 50);
    lab.value("project", Some("1.2.1"), 103);
}

#[test]
fn only_one_writer_can_publish_against_the_same_base() {
    let lab = Lab::project();
    lab.write("front.deep", &front(200));
    lab.write("back.deep", &back(7));
    let first = lab.start(&["commit", "project", "1.2.1", "1.2.2", "front.deep"]);
    let second = lab.start(&["commit", "project", "1.2.1", "1.2.3", "back.deep"]);
    let a = finish(first);
    let b = finish(second);
    assert_ne!(a.0, b.0, "expected one successful writer: {a:?} {b:?}");
    let (win, lose, value) = if a.0 {
        ("1.2.2", "1.2.3", 203)
    } else {
        ("1.2.3", "1.2.2", 107)
    };
    lab.value("project", None, value);
    lab.value("project", Some(win), value);
    lab.expect(&["run", "project", lose], false);
    lab.value("project", Some("1.2.1"), 103);
}

#[test]
fn revoked_content_cannot_be_rerun_restored_or_resubmitted() {
    let lab = Lab::project();
    lab.write("front.deep", &front(200));
    lab.expect(&["revoke", "project", "1.2.1", "front"], false);
    lab.expect(&["commit", "project", "1.2.1", "1.2.2", "front.deep"], true);
    lab.expect(&["revoke", "project", "1.2.1", "front"], true);
    lab.write("front.deep", &front(100));
    for args in [
        vec!["run", "project", "1.2.1"],
        vec!["rollback", "project", "1.2.2", "1.2.3", "1.2.1", "front"],
        vec!["commit", "project", "1.2.2", "1.2.3", "front.deep"],
    ] {
        assert!(lab.expect(&args, false).contains("E_REVOKED"));
    }
    lab.value("project", None, 203);
}

#[test]
fn corrupt_object_and_missing_policy_deny_execution() {
    let lab = Lab::project();
    let root = lab.0.join("project/.deep");
    fs::rename(root.join("revoked"), root.join("missing")).unwrap();
    lab.expect(&["run", "project"], false);
    fs::rename(root.join("missing"), root.join("revoked")).unwrap();
    let head = fs::read_to_string(root.join("HEAD")).unwrap();
    let manifest = fs::read_to_string(root.join("objects").join(head)).unwrap();
    let front = manifest
        .lines()
        .find_map(|s| s.strip_prefix("front "))
        .unwrap();
    fs::write(root.join("objects").join(front), b"modified").unwrap();
    assert!(lab
        .expect(&["run", "project"], false)
        .contains("E_INTEGRITY"));
}

#[test]
fn warm_preview_preserves_head_and_comments_reuse_code() {
    use std::io::Write;
    let lab = Lab::project();
    lab.write("front.deep", &front(200));
    fs::create_dir(lab.0.join("other")).unwrap();
    lab.write("other/front.deep", &format!("// comment\n{}", front(200)));
    let mut p = Command::new(env!("CARGO_BIN_EXE_deep"))
        .current_dir(&lab.0)
        .args(["serve", "project"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    p.stdin.take().unwrap().write_all(
        b"run\ntry 1.2.1 front.deep\nrun\ncommit 1.2.1 1.2.2 other/front.deep\nrollback 1.2.2 1.2.3 1.2.1 front\nquit\n"
    ).unwrap();
    let out = p.wait_with_output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 6, "{text}");
    assert!(lines[1].contains("\"compiled\":[\"front.get\"]"));
    for (i, v) in [103, 203, 103, 203, 103].iter().enumerate() {
        assert_eq!(scalar(lines[i], "value"), v.to_string(), "{text}");
        if i >= 2 {
            assert!(lines[i].contains("\"compiled\":[]"), "{text}")
        }
    }
    lab.value("project", None, 103);
}

#[test]
fn demo_and_explicit_call() {
    let lab = Lab::new();
    let demo = lab.expect(&["demo", "release"], true);
    for n in [10014, 11014, 11015, 10015] {
        assert!(demo.contains(&format!("\"value\":{n}")))
    }
    lab.value("release", None, 10015);
    let reply = lab.expect(&["call", "release/fix/front.deep", "pages", "101"], true);
    assert_eq!(scalar(&reply, "value"), "11");
    assert!(lab
        .expect(&["call", "release/fix/front.deep", "pages", "-1"], false)
        .contains("E_REQUIRES"));
    lab.expect(&["demo", "release"], false);
    let shown = lab.expect(&["show", "release", "front", "1.2.2"], true);
    assert!(shown.contains("return 1 + (rows - 1) / 10;"));
}

#[test]
fn patch_size_is_checked_on_the_final_snapshot() {
    let lab = Lab::project();
    let pad = |s: String, kib: usize| format!("{s}\n//{}", "x".repeat(1024 * kib));
    lab.write("front.deep", &pad(front(200), 253));
    lab.write("back.deep", &pad(back(9), 252));
    lab.write("extra.deep", &pad("module extra;".into(), 5));
    lab.expect(
        &[
            "commit",
            "project",
            "1.2.1",
            "big",
            "front.deep",
            "back.deep",
            "extra.deep",
        ],
        true,
    );
    lab.write("front.deep", &pad(front(300), 255));
    lab.write("back.deep", &back(10));
    for (a, b) in [("front.deep", "back.deep"), ("back.deep", "front.deep")] {
        let res = lab.expect(&["try", "project", "big", a, b], true);
        assert_eq!(scalar(&res, "value"), "310");
    }
    lab.value("project", None, 209);
}

#[test]
fn only_verified_sessions_may_publish() {
    let lab = Lab::project();
    lab.write("front.deep", &front(200));
    for mode in ["native", "vm"] {
        let reply = lab.expect(&["--backend", mode, "run", "project"], true);
        assert!(reply.contains(&format!("\"backend\":\"{mode}\"")));
        assert_eq!(scalar(&reply, "value"), "103");
        let bytes = scalar(&reply, "native_bytes").parse::<usize>().unwrap();
        assert_eq!(bytes > 0, mode == "native");
        let result = lab.expect(
            &[
                "--backend",
                mode,
                "commit",
                "project",
                "1.2.1",
                "next",
                "front.deep",
            ],
            false,
        );
        assert!(result.contains("E_POLICY"));
    }
    lab.value("project", None, 103);
}

#[test]
fn compact_output_preserves_rejections_and_publishes_identical_snapshots() {
    let lab = Lab::project();
    lab.expect(&["export", "project", "1.2.1", "other"], true);
    lab.expect(&["--compact", "init", "other", "1.2.1"], true);
    lab.write("front.deep", &front(-2));
    let err = lab.expect(&["commit", "project", "1.2.1", "fix", "front.deep"], false);
    assert_eq!(
        err,
        lab.expect(
            &["--compact", "commit", "other", "1.2.1", "fix", "front.deep"],
            false
        )
    );
    lab.write("front.deep", &front(200));
    let a = lab.expect(&["commit", "project", "1.2.1", "fix", "front.deep"], true);
    let b = lab.expect(
        &["--compact", "commit", "other", "1.2.1", "fix", "front.deep"],
        true,
    );
    assert_eq!(scalar(&a, "value"), scalar(&b, "value"));
    assert_eq!(scalar(&b, "test_count"), "1");
    assert_eq!(
        fs::read(lab.0.join("project/.deep/HEAD")).unwrap(),
        fs::read(lab.0.join("other/.deep/HEAD")).unwrap()
    );
}
