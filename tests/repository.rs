use deep::Repository;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};
const DEEP: &str = env!("CARGO_BIN_EXE_deep");
const FILES: &str = env!("CARGO_MANIFEST_DIR");
struct Lab(PathBuf);
impl Lab {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let tmp = std::env::var_os("DEEP_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        fs::create_dir_all(&tmp).unwrap();
        let dir = tmp.canonicalize().unwrap().join(format!(
            "deep-api-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        for f in ["app.deep", "billing.deep", "checks.deep"] {
            fs::copy(
                Path::new(FILES).join("examples/orders").join(f),
                dir.join(f),
            )
            .unwrap();
        }
        Self(dir)
    }
    fn init(&self) -> Repository {
        Repository::init(&self.0, Path::new(DEEP), "v1", None).unwrap()
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn embedded_session_restores_a_single_function() {
    let lab = Lab::new();
    let mut r = lab.init();
    let mut other = Repository::open_pinned(&lab.0, Path::new(DEEP), r.project_id()).unwrap();
    assert!(Repository::open_pinned(&lab.0, Path::new(DEEP), "wrong").is_err());
    let edits = Path::new(FILES).join("examples/patch");
    r.compact(true);
    assert!(r
        .run(None)
        .unwrap()
        .contains(r#""value":{"first":10,"second":14}"#));
    assert!(r
        .preview_patch("v1", "billing.pages", &edits.join("front.body"))
        .unwrap()
        .contains(r#""published":false"#));
    assert_eq!(r.version(), "v1");
    r.patch("v1", "v2", "billing.pages", &edits.join("front.body"))
        .unwrap();
    assert!(other.run(None).unwrap_err().contains("E_STALE"));
    other.reload().unwrap();
    assert!(other.run(None).unwrap().contains(r#""compiled":["#));
    assert!(r
        .patch("v2", "v3", "billing.refund", &edits.join("back.body"))
        .unwrap()
        .contains(r#""first":11,"second":15"#));
    let before = r.body("billing.refund").unwrap();
    assert!(r
        .rollback("v3", "v4", "v1", Some("checks.test_pages"))
        .unwrap_err()
        .contains("E_FROZEN"));
    let response = r.rollback("v3", "v4", "v1", Some("billing.pages")).unwrap();
    assert!(
        response.contains(r#""first":10,"second":15"#)
            && response.contains(r#""compiled_count":0"#)
    );
    let after = r.body("billing.refund").unwrap();
    assert_eq!(before.replace("\"v3\"", "\"v4\""), after);
    r.reload().unwrap();
    assert_eq!(r.version(), "v4");
    assert!(r
        .run(Some("v3"))
        .unwrap()
        .contains(r#""first":11,"second":15"#));
    r.revoke("v3", "billing").unwrap();
    assert!(r
        .rollback("v4", "v5", "v3", Some("billing.pages"))
        .unwrap_err()
        .contains("E_REVOKED"));
    assert_eq!(r.version(), "v4");
}
#[test]
fn serve_format_applies_to_one_request_and_keeps_worker_hot() {
    let lab = Lab::new();
    lab.init();
    for short in [false, true] {
        let mut cmd = Command::new(DEEP);
        if short {
            cmd.arg("--compact");
        }
        let mut p = cmd
            .arg("serve")
            .arg(&lab.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let opt = if short { "--full" } else { "--compact" };
        writeln!(
            p.stdin.take().unwrap(),
            "run\n{opt} run\nrun\n--compact run unknown\n--full run unknown\nquit"
        )
        .unwrap();
        let output = p.wait_with_output().unwrap();
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        let rows: Vec<_> = text.lines().collect();
        assert_eq!(rows.len(), 6);
        for (i, compact) in [short, !short, short].into_iter().enumerate() {
            assert_eq!(rows[i].contains("compiled_count"), compact);
            assert_eq!(rows[i].contains("elapsed_us"), !compact);
            if i > 0 {
                assert!(rows[i].contains(if compact {
                    r#""compiled_count":0"#
                } else {
                    r#""compiled":[]"#
                }));
            }
        }
        assert_eq!(rows[3], rows[4]);
        assert!(rows[3].contains("E_VERSION"));
    }
}
#[test]
fn missing_inputs_are_identical() {
    let dir = Lab::new();
    let mut replies = vec![];
    for args in [
        vec!["run", "missing.deep"],
        vec!["call", "missing.deep", "main"],
        vec!["check", "missing.deep"],
    ] {
        let reply = Command::new(DEEP)
            .current_dir(&dir.0)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(reply.status.code(), Some(1));
        replies.push(String::from_utf8(reply.stdout).unwrap());
    }
    assert!(replies[0].contains("E_IO"));
    assert_eq!(replies[0], replies[1]);
    assert_eq!(replies[1], replies[2]);
}
