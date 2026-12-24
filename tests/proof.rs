//! Exercise publication policy with the real worker and version repository.
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};
const EXE: &str = env!("CARGO_BIN_EXE_deep");
const ROOT: &str = env!("CARGO_MANIFEST_DIR");
fn deep(args: &[&str], ok: bool) -> String {
    let result = Command::new(EXE).args(args).output().unwrap();
    let text = String::from_utf8(result.stdout).unwrap();
    assert_eq!(result.status.success(), ok, "{args:?}: {text}");
    assert_eq!(text.lines().count(), 1);
    text
}
fn has(text: &str, items: &[&str]) {
    for item in items {
        assert!(text.contains(item), "missing {item}: {text}");
    }
}
struct Lab(PathBuf);
impl Lab {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::var_os("DEEP_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = root.join(format!(
            "proof-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        for name in ["app.deep", "billing.deep", "checks.deep"] {
            fs::copy(
                Path::new(ROOT).join("examples/proof").join(name),
                dir.join(name),
            )
            .unwrap();
        }
        Self(dir)
    }
    fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
    fn head(&self) -> Vec<u8> {
        fs::read(self.0.join(".deep/HEAD")).unwrap()
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn static_reports_single_file_and_ledger() {
    let file = Path::new(ROOT).join("examples/proof/billing.deep");
    // Some reports in this fixture are deliberately unknown; --advisory keeps
    // the historical "report available" exit while the receipt still carries
    // proved:false. Strict exit behaviour is covered separately.
    let query = |name| deep(&["--advisory", "prove", file.to_str().unwrap(), name], true);
    let pages = query("pages");
    has(
        &pages,
        &[
            "\"static_proof\":",
            "\"status\":\"proved\"",
            "\"mode\":\"sample\"",
            "\"input_regions\":[[[0,1000000000000]]]",
            "\"vm_samples\":",
            "\"sha256\":",
            "\"return_paths\":2",
        ],
    );
    has(
        &query("band"),
        &[
            "\"mode\":\"all_reported_inputs\"",
            "\"checked\":4",
            "\"excluded\":3",
        ],
    );
    has(
        &query("counted"),
        &[
            r#""status":"proved""#,
            "induction-v1",
            "iterations_remaining",
        ],
    );
    has(
        &query("by_two"),
        &["\"status\":\"unknown\"", "unsupported_loop"],
    );
    let lab = Lab::new();
    let dir = lab.path();
    deep(&["init", dir, "v0"], true);
    let evidence = deep(&["evidence", dir], true);
    has(
        &evidence,
        &[
            "\"proof\":\"not_proven\"",
            "\"static_required\":3",
            "\"static_proved\":4",
            "\"static_unknown\":1",
            "\"static_no_contract\":2",
            "\"static_proofs\":[",
            "\"vm_replay\":",
            "\"status\":\"not_observed\"",
        ],
    );
    let baseline = lab.head();
    has(
        &deep(&["prove", dir, "billing.pages", "v0"], true),
        &[
            "\"version\":\"v0\"",
            "\"input_regions\":[[[0,1000000000000]]]",
        ],
    );
    let bad = Path::new(ROOT).join("examples/proof-edits/fail37.body");
    let err = deep(
        &[
            "patch",
            dir,
            "v0",
            "bad",
            "billing.pages",
            bad.to_str().unwrap(),
        ],
        false,
    );
    has(
        &err,
        &[
            "E_UNPROVEN",
            "postcondition_not_implied",
            "billing.pages",
            r#""args":[37]"#,
        ],
    );
    assert_eq!(lab.head(), baseline);
    let good = Path::new(ROOT).join("examples/proof-edits/rewrite.body");
    deep(
        &[
            "patch",
            dir,
            "v0",
            "v1",
            "billing.pages",
            good.to_str().unwrap(),
        ],
        true,
    );
    has(
        &deep(&["prove", dir, "billing.pages", "v0"], true),
        &["\"status\":\"proved\""],
    );
    has(
        &deep(&["audit", dir, "v0"], true),
        &["\"evidence_match\":true"],
    );
    has(
        &deep(&["audit", dir, "v1"], true),
        &["\"evidence_match\":true"],
    );
}

#[test]
fn required_proof_cannot_be_disguised_as_editable_assertions() {
    for (target, code) in [
        ("app.main", "missing_frozen_postcondition"),
        ("billing.by_two", "unsupported_loop"),
        ("billing.missing", "E_UNPROVEN"),
    ] {
        let lab = Lab::new();
        fs::write(
            lab.0.join("checks.deep"),
            format!(
                "module checks;\n// deep:prove {target}\nfn test_ok()->Bool {{return true;}}\n"
            ),
        )
        .unwrap();
        fs::write(
            lab.0.join("app.deep"),
            "module app; fn main()->I64 {assert true; return 1;}",
        )
        .unwrap();
        has(
            &deep(&["init", lab.path(), "v0"], false),
            &["E_UNPROVEN", code],
        );
        assert!(!lab.0.join(".deep/HEAD").exists());
    }
}

#[test]
fn explicit_gate_is_required_to_reject_an_unproven_edit() {
    let lab = Lab::new();
    let src = fs::read_to_string(lab.0.join("checks.deep")).unwrap();
    fs::write(
        lab.0.join("checks.deep"),
        src.replace("// deep:prove billing.pages", ""),
    )
    .unwrap();
    deep(&["init", lab.path(), "v0"], true);
    let bad = Path::new(ROOT).join("examples/proof-edits/fail37.body");
    deep(
        &[
            "patch",
            lab.path(),
            "v0",
            "v1",
            "billing.pages",
            bad.to_str().unwrap(),
        ],
        true,
    );
    has(
        &deep(&["--advisory", "prove", lab.path(), "billing.pages"], true),
        &[
            "\"status\":\"unknown\"",
            "postcondition_not_implied",
            "\"proved\":false",
            "\"verdict\":\"refuted\"",
        ],
    );
    has(
        &deep(&["probe", lab.path(), "billing.pages", "1", "100"], false),
        &["E_ENSURES", "[37]"],
    );
}

#[test]
fn gate_rechecks_a_changed_leaf_even_when_the_caller_is_unchanged() {
    let lab = Lab::new();
    lab.write_file("billing.deep","module billing; fn fee(x:I64)->I64 requires x>=0 && x<=100000; ensures result>=0; {return x/10;}");
    lab.write_file("app.deep","module app; fn total(x:I64)->I64 requires x>=0 && x<=100000; ensures result>=x; {return x+billing.fee(x);} fn main()->I64 {return total(0);}");
    lab.write_file(
        "checks.deep",
        "module checks;\n// deep:prove app.total\nfn test_empty()->Bool {return app.main()==0;}",
    );
    deep(&["init", lab.path(), "v0"], true);
    let r = deep(&["prove", lab.path(), "app.total"], true);
    has(
        &r,
        &[
            "\"leaf_functions\":[\"billing.fee\"]",
            "\"status\":\"proved\"",
            "\"mode\":\"sample\"",
        ],
    );
    let baseline = lab.head();
    lab.write_file("bad.body", "{return -x;}");
    let body = lab.0.join("bad.body");
    let r = deep(
        &[
            "patch",
            lab.path(),
            "v0",
            "v1",
            "billing.fee",
            body.to_str().unwrap(),
        ],
        false,
    );
    has(
        &r,
        &[
            "E_UNPROVEN",
            "callee_postcondition_not_implied",
            "app.total",
        ],
    );
    assert_eq!(lab.head(), baseline);
}

#[test]
fn prove_receipts_name_the_verdict_and_fail_when_not_proved() {
    let file = Path::new(ROOT).join("examples/proof/billing.deep");
    let file = file.to_str().unwrap();
    let proved = deep(&["--compact", "prove", file, "pages"], true);
    has(
        &proved,
        &["\"proved\":true", "\"verdict\":\"proved\"", "\"ok\":true"],
    );
    assert!(!proved.contains("\"suggestion\""), "{proved}");

    let not_proved = deep(&["--compact", "prove", file, "by_two"], false);
    has(
        &not_proved,
        &[
            "\"ok\":false",
            "\"proved\":false",
            "\"verdict\":\"unknown\"",
            "\"code\":\"E_PROOF\"",
            "\"suggestion\":",
            "\"static_proof\":",
        ],
    );
    // The explicit query mode keeps exit 0 while the verdict stays honest.
    let advisory = deep(&["--compact", "--advisory", "prove", file, "by_two"], true);
    has(
        &advisory,
        &["\"ok\":true", "\"proved\":false", "\"verdict\":\"unknown\""],
    );
}

impl Lab {
    fn write_file(&self, name: &str, code: &str) {
        fs::write(self.0.join(name), code).unwrap();
    }
}
