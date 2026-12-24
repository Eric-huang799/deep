//! Integration tests exercise the same worker and storage as a real host.
use deep::Repository;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU32, Ordering},
};
const EXE: &str = env!("CARGO_BIN_EXE_deep");
const ROOT: &str = env!("CARGO_MANIFEST_DIR");

struct Lab(PathBuf);
impl Lab {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::var_os("DEEP_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        fs::create_dir_all(&root).unwrap();
        let path = root.canonicalize().unwrap().join(format!(
            "deep-evidence-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn write(&self, file: &str, source: &str) {
        fs::write(self.0.join(file), source).unwrap()
    }
    fn init(&self) -> Repository {
        Repository::init(&self.0, Path::new(EXE), "a", None).unwrap()
    }
    fn verified() -> Self {
        let lab = Self::new();
        for file in ["app.deep", "checks.deep", "billing.deep"] {
            fs::copy(
                Path::new(ROOT).join("examples/verified").join(file),
                lab.0.join(file),
            )
            .unwrap();
        }
        lab
    }
    fn head(&self) -> String {
        fs::read_to_string(self.0.join(".deep/HEAD")).unwrap()
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn contains(text: &str, parts: &[&str]) {
    for p in parts {
        assert!(text.contains(p), "missing {p} in {text}")
    }
}
#[test]
fn missed_input_and_property_block_both_publications() {
    let lab = Lab::verified();
    let mut r = lab.init();
    let head = lab.head();
    for (f, path, err, args, result) in [
        (
            "billing.pages",
            "missed-page.body",
            "E_ENSURES",
            "[37]",
            "3",
        ),
        (
            "billing.refund",
            "missed-cent.body",
            "E_PROPERTY",
            "[10]",
            "false",
        ),
    ] {
        let body = Path::new(ROOT).join("examples/patch").join(path);
        let failure = r.patch("a", "b", f, &body).unwrap_err();
        contains(
            &failure,
            &[
                err,
                "counterexample",
                args,
                &format!("\"result\":{result}"),
                "\"probe\":",
            ],
        );
        assert!(!failure.contains("\"line\":0,"));
        assert_eq!(head, lab.head());
        assert_eq!(r.version(), "a");
    }
    r.patch(
        "a",
        "b",
        "billing.pages",
        &Path::new(ROOT).join("examples/patch/front.body"),
    )
    .unwrap();
    r.reload().unwrap();
    assert_eq!(r.version(), "b");
    for v in ["a", "b"] {
        contains(&r.audit(Some(v)).unwrap(), &["\"evidence_match\":true"])
    }
}
#[test]
fn original_record_survives_preview_and_reports_untested_contracts() {
    let lab = Lab::verified();
    let mut r = lab.init();
    let full = r.evidence(None).unwrap();
    contains(
        &full,
        &[
            "\"recorded\":true",
            "\"proof\":\"not_proven\"",
            "\"observed\":4",
            "\"not_observed\":2",
            "billing.shipping",
            "\"checked\":201",
            "\"excluded\":2",
            "\"sweep_count\":2",
            "\"status\":\"bounded_pass\"",
        ],
    );
    r.probe("billing.shipping", &[(0, 10)]).unwrap();
    assert_eq!(r.evidence(None).unwrap(), full);
    r.compact(true);
    assert!(!r.evidence(None).unwrap().contains("obligations"));
    assert!(r.audit(None).unwrap().contains("\"evidence_match\":true"));
    let report = r.impact("billing.refund", None).unwrap();
    contains(
        &report,
        &[
            "checks.rounding",
            "checks.test_empty",
            "\"entry_affected\":true",
        ],
    );
    assert!(!report.contains("\"affected\":["));
}
#[test]
fn two_dimensional_box_and_integer_endpoints_are_checked_without_overflow() {
    let lab = Lab::new();
    lab.write("app.deep","module app;fn main()->I64{return 1;} fn f(a:I64,b:I64)->I64 requires b>=0; ensures result==a; {return a;}");
    lab.write(
        "checks.deep",
        "module checks;\r\n// @sweep app.f -1 1 -1 1\r\nfn test_a()->Bool{return true;}",
    );
    let mut r = lab.init();
    contains(
        &r.evidence(None).unwrap(),
        &["\"checked\":6", "\"excluded\":3"],
    );
    for a in [i64::MIN, i64::MAX] {
        contains(
            &r.probe("app.f", &[(a, a), (0, 0)]).unwrap(),
            &["\"checked\":1"],
        )
    }
    for box_ in [
        [(2, 1), (0, 0)],
        [(0, 1), (-5, -1)],
        [(i64::MIN, i64::MAX), (0, 0)],
        [(0, 64), (0, 63)],
    ] {
        assert!(r.probe("app.f", &box_).unwrap_err().contains("E_DOMAIN"))
    }
    assert!(r
        .probe("app.f", &[(0, 63), (0, 63)])
        .unwrap()
        .contains("\"checked\":4096"));
}
#[test]
fn nested_bad_call_is_not_an_excluded_top_level_input() {
    let lab = Lab::new();
    lab.write("app.deep","module app;fn main()->I64{return 1;}fn f(x:I64)->I64{return g(x-1);} fn g(y:I64)->I64 requires y>=0; {return y;}");
    lab.write(
        "checks.deep",
        "module checks;fn test_ok()->Bool{return true;}",
    );
    let mut r = lab.init();
    let err = r.probe("app.f", &[(0, 2)]).unwrap_err();
    contains(
        &err,
        &[
            "E_REQUIRES",
            r#""counterexample":{"function":"app.g","args":[-1]"#,
            r#""probe":{"function":"app.f","args":[0]"#,
        ],
    );
    assert!(r
        .probe("app.g", &[(0, 1)])
        .unwrap()
        .contains("\"checked\":2"));
}
#[test]
fn cyclic_impact_is_finite_and_deduplicated() {
    let lab = Lab::new();
    lab.write("app.deep","module app;fn f(x:I64)->I64{if x==0{return 0;}return g(x-1);}fn g(x:I64)->I64{return f(x);}fn main()->I64{return f(4)+f(2);}");
    lab.write(
        "checks.deep",
        "module checks;fn test_cycle()->Bool{return app.main()==0;}",
    );
    let mut r = lab.init();
    let v = r.impact("app.f", None).unwrap();
    contains(
        &v,
        &[
            "\"affected_count\":4",
            "\"edges\":4",
            "\"recursive\":true",
            "\"direct_count\":2",
            "checks.test_cycle",
        ],
    );
    assert!(r
        .impact("app.missing", None)
        .unwrap_err()
        .contains("E_UNKNOWN_NAME"));
}
#[test]
fn edited_report_never_verifies() {
    let lab = Lab::verified();
    let mut r = lab.init();
    let manifest = fs::read_to_string(lab.0.join(".deep/objects").join(lab.head())).unwrap();
    let header = manifest.lines().next().unwrap();
    contains(header, &["tests=passed", "proof=not_proven"]);
    let eid = header.split_ascii_whitespace().last().unwrap();
    lab.write(&format!(".deep/objects/{eid}"), "bad");
    assert!(r.evidence(None).unwrap_err().contains("E_INTEGRITY"));
    assert!(r.audit(None).unwrap_err().contains("E_INTEGRITY"));
}
#[test]
fn rejected_declarations_and_fuel_do_not_initialize() {
    for (directive, code) in [
        ("// @sweep app.x -10 -1", "E_DOMAIN"),
        ("// @property app.x 1 2", "E_DOMAIN"),
        ("// @sweep app.x 0 4095\n// @sweep app.x 1 1", "E_DOMAIN"),
        ("// @sweep app.x 0 1", "E_FUEL"),
    ] {
        let lab = Lab::new();
        lab.write("app.deep","module app;fn main()->I64{return 1;}fn x(n:I64)->I64 requires n>=0; {while true{} return n;}");
        lab.write(
            "checks.deep",
            &format!("module checks;\n{directive}\nfn test_ok()->Bool{{return true;}}"),
        );
        let out = Command::new(EXE)
            .arg("init")
            .arg(&lab.0)
            .arg("a")
            .output()
            .unwrap();
        assert!(!out.status.success());
        contains(&String::from_utf8(out.stdout).unwrap(), &[code]);
        assert!(!lab.0.join(".deep/HEAD").exists())
    }
}
#[test]
fn compact_reload_preserves_explicit_access_to_the_log() {
    use std::{io::Write, process::Stdio};
    let lab = Lab::verified();
    lab.init();
    let mut p = Command::new(EXE)
        .args(["--compact", "serve"])
        .arg(&lab.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(p.stdin.take().unwrap(), "reload\n--full reload\nlog\nquit").unwrap();
    let out = p.wait_with_output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let rows: Vec<_> = text.lines().collect();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0], r#"{"ok":true,"head":"a","version_count":1}"#);
    for v in &rows[1..3] {
        contains(v, &["history", &lab.head()])
    }
}
