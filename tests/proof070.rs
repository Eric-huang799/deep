//! Full worker and version-store checks of the 0.7 proof gates.
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Lab(PathBuf);
impl Lab {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::var_os("DEEP_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let path = root.join(format!(
            "v7-proof-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/proof070");
        for item in fs::read_dir(src).unwrap() {
            let item = item.unwrap();
            if item.file_type().unwrap().is_file() {
                fs::copy(item.path(), path.join(item.file_name())).unwrap();
            }
        }
        Lab(path)
    }

    fn cmd(&self, args: &str, ok: bool, fields: &[&str]) -> String {
        let res = Command::new(env!("CARGO_BIN_EXE_deep"))
            .args(args.split_whitespace())
            .current_dir(&self.0)
            .output()
            .unwrap();
        let data = String::from_utf8(res.stdout).unwrap();
        assert_eq!(res.status.success(), ok, "{args}: {data}");
        assert_eq!(data.lines().count(), 1);
        for f in fields {
            assert!(data.contains(f), "{args}: expected {f}: {data}");
        }
        data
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
fn deep_dependency_edit_invalidates_caller_proof_and_rollback_restores_it() {
    let lab = Lab::new();
    lab.cmd("init . v0", true, &[r#""static_required":4"#]);
    lab.cmd(
        "prove . app.total",
        true,
        &[
            r#""call_depth":2"#,
            "tariffs.units",
            "pricing.service",
            r#""iterations":[0,4096]"#,
            r#""rank":"iterations_remaining""#,
            r#""termination":true"#,
        ],
    );
    let before = lab.head();
    lab.cmd(
        "--compact patch . v0 bad tariffs.units bad.body",
        false,
        &[
            "E_UNPROVEN",
            r#""function":"app.total""#,
            r#""args":[37]"#,
            r#""result":null"#,
        ],
    );
    assert_eq!(before, lab.head());
    lab.cmd(
        "patch . v0 v1 tariffs.units direct.body",
        true,
        &["static_required"],
    );
    lab.cmd("prove . app.total", true, &[r#""loop_invariants":[]"#]);
    lab.cmd(
        "rollback . v1 v2 v0 tariffs.units",
        true,
        &["static_required"],
    );
    lab.cmd("prove . app.total", true, &["iterations_remaining"]);
    for v in ["v0", "v1", "v2"] {
        lab.cmd(&format!("audit . {v}"), true, &[r#""evidence_match":true"#]);
    }
}

#[test]
fn partition_certificates_and_failed_candidates() {
    let lab = Lab::new();
    lab.cmd("init . v0", true, &["static_required"]);
    lab.cmd(
        "prove . bounds.distance",
        true,
        &[
            r#""method":"partition-v1""#,
            r#""outcome":"covered""#,
            r#""checked":66"#,
            r#""excluded_boxes":"#,
        ],
    );
    lab.cmd(
        "prove . bounds.square",
        true,
        &[r#""proved_boxes":2"#, r#""mode":"sample""#],
    );
    let before = lab.head();
    for (body, why) in [
        ("{return x*x-1;}", "postcondition_not_implied"),
        ("{return 9223372036854775807+x;}", "possible_overflow"),
        ("{return 1/x;}", "possible_zero_divisor"),
    ] {
        fs::write(lab.0.join("mutant.body"), body).unwrap();
        lab.cmd(
            "patch . v0 bad bounds.square mutant.body",
            false,
            &["E_UNPROVEN", why, "counterexample"],
        );
        assert_eq!(lab.head(), before);
    }
}

#[test]
fn no_assumption_from_loop_assertions_or_unknown_termination() {
    let lab = Lab::new();
    lab.cmd("init . v0", true, &["static_required"]);
    let before = lab.head();
    for (body, why) in [
        (
            "{var i=0; while i<n {assert i<2; i=i+1;} return 3*i;}",
            "callee_assertion_not_implied",
        ),
        (
            "{var i=0; while i<n {i=i-1;} return 3*i;}",
            "unsupported_loop",
        ),
        (
            "{var i=0; var limit=n; while i<limit {i=i+1;limit=limit+1;} return 3*i;}",
            "unsupported_loop",
        ),
        (
            "{var i=0; while i<n {i=i+1;break;} return 3*i;}",
            "unsupported_loop",
        ),
        (
            "{var i=0; while i<n {i=i+1;i=i-1;} return 3*i;}",
            "unsupported_loop",
        ),
        ("{return pricing.quote(n);}", "unsupported_call"),
    ] {
        fs::write(lab.0.join("mutant.body"), body).unwrap();
        lab.cmd(
            "patch . v0 bad tariffs.units mutant.body",
            false,
            &["E_UNPROVEN", why],
        );
        assert_eq!(lab.head(), before);
    }
}

#[test]
fn signed_refund_conservation_over_four_wide_ranges() {
    let lab = Lab::new();
    lab.cmd("init . v0", true, &["static_required"]);
    lab.cmd(
        "prove . settlement.net",
        true,
        &[
            r#""method":"interval-v2""#,
            r#""status":"proved""#,
            "pricing.gross",
            "pricing.release",
        ],
    );
    lab.cmd(
        "invoke . v0 settlement.net 1200 40 3 2000",
        true,
        &[r#""value":-757"#],
    );
    let before = lab.head();
    fs::write(
        lab.0.join("wrong.body"),
        "{ return (amount - refund) + delivery + 1; }",
    )
    .unwrap();
    lab.cmd(
        "patch . v0 bad pricing.release wrong.body",
        false,
        &[
            "E_UNPROVEN",
            "settlement.net",
            "counterexample",
            r#""args":[0,0,0,0]"#,
        ],
    );
    assert_eq!(lab.head(), before);
}
