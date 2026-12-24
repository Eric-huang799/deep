//! Exercise the public CLI with a new host and worker for every step.
use std::{
    fs,
    path::{Path, PathBuf},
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
            "deep-ports-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn trade() -> Self {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/trade");
        let f = Self::new();
        for name in ["deep.ws", "coupon.body", "review.body", "over-budget.body"] {
            fs::copy(source.join(name), f.0.join(name)).unwrap();
        }
        for p in ["invoice", "risk", "payout"] {
            for name in ["app", "checks"] {
                let file = format!("packages/{p}/{name}.deep");
                f.write(&file, &fs::read_to_string(source.join(&file)).unwrap());
            }
        }
        f
    }
    fn write(&self, path: &str, text: &str) {
        let p = self.0.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }
    fn run(&self, cmd: &str, ok: bool, tokens: &[&str]) -> String {
        let head = self.0.join(".deep-work/HEAD");
        let prior = fs::read(&head).ok();
        let out = Command::new(env!("CARGO_BIN_EXE_deep"))
            .current_dir(&self.0)
            .args(cmd.split_ascii_whitespace())
            .output()
            .unwrap();
        let raw = String::from_utf8(out.stdout).unwrap();
        assert_eq!(out.status.success(), ok, "{cmd} {raw}");
        assert!(raw.contains(&format!("\"ok\":{ok}")), "{cmd} {raw}");
        assert_eq!(raw.lines().count(), 1, "{cmd}");
        for expected in tokens {
            assert!(raw.contains(expected), "{cmd} missing {expected} in {raw}");
        }
        if !ok {
            assert_eq!(fs::read(head).ok(), prior, "{cmd} failed but published");
        }
        raw
    }
    fn ok(&self, cmd: &str, tokens: &[&str]) -> String {
        self.run(cmd, true, tokens)
    }
    fn no(&self, cmd: &str, code: &str) {
        self.run(cmd, false, &[code]);
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn field_only_change_reaches_consumers_and_can_be_reverted() {
    let f = Fixture::trade();
    let first = f.ok(
        "ws init . v0",
        &[
            r#""value":{"first":11270,"second":0}"#,
            r#""invoice":{"coupon":1000,"insured":true,"fees":{"first":180,"second":50}}"#,
            r#""payout":{"allowed":true,"charge":230}"#,
            r#""risk":{"reserve":0}"#,
            r#""risk":true"#,
        ],
    );
    let key = first
        .split("\"state\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    // Editing the import file cannot weaken the release's frozen schema.
    f.write("deep.ws", "package invoice\nroot invoice\n");
    f.ok(
        "ws patch . v0 v1 invoice.app.coupon coupon.body",
        &[
            r#""value":{"first":10870,"second":0}"#,
            r#""coupon":1400"#,
            r#""invoice":{"first":12000,"second":500}"#,
        ],
    );
    f.ok(
        "ws merge . v0 v2 invoice.app.insured review.body",
        &[
            r#""value":{"first":0,"second":11100}"#,
            r#""risk":{"reserve":11100}"#,
            r#""allowed":false"#,
            r#""rebased":true"#,
        ],
    );
    f.ok(
        "ws audit . v1",
        &[r#""evidence_match":true"#, r#""coupon":1400"#],
    );
    f.ok(
        "ws evidence . invoice v0",
        &[r#""outputs":{"coupon":1000,"insured":true"#],
    );
    f.ok(
        "ws rollback . v2 v3 v0 invoice.app.coupon",
        &[
            r#""value":{"first":0,"second":11500}"#,
            r#""coupon":1000,"insured":false"#,
        ],
    );
    f.run(
        "ws patch . v3 invalid invoice.app.coupon over-budget.body",
        false,
        &["E_TEST", r#""package":"payout""#],
    );
    f.ok("ws status .", &[r#""version":"v3""#]);
    f.ok("ws rollback . v3 v4 v0", &[key]);
    f.ok("ws audit .", &[key, r#""evidence_match":true"#]);
    f.ok("ws export . v2 recovered", &[]);
    f.ok(
        "ws --no-cache init recovered imported",
        &[r#""value":{"first":0,"second":11100}"#],
    );
}

#[test]
fn reject_wrong_or_unrepresentable_declarations() {
    let f = Fixture::trade();
    let graph = fs::read_to_string(f.0.join("deep.ws")).unwrap();
    for declaration in [
        "output invoice",
        "output invoice main:Pair",
        "output unknown x:I64",
        "output invoice coupon:I64 coupon:Bool",
        "output invoice fees:Pair\noutput invoice insured:Bool",
        "output invoice coupon:F32x4",
        "output invoice if:I64",
        "output invoice coupon :I64",
        "output invoice coupon:Bool",
        "output invoice missing:I64",
    ] {
        f.write(
            "deep.ws",
            &graph.replace(
                "output invoice coupon:I64 insured:Bool fees:Pair",
                declaration,
            ),
        );
        f.no("ws init . v0", "E_GRAPH");
    }
    f.write(
        "deep.ws",
        "package a\npackage a__f\npackage out a a__f\noutput a f:I64\nroot out",
    );
    f.no("ws init . v0", "E_GRAPH");
    let fields = (0..17)
        .map(|n| format!("f{n}:I64"))
        .collect::<Vec<_>>()
        .join(" ");
    f.write(
        "deep.ws",
        &format!("package invoice\noutput invoice {fields}\nroot invoice\n"),
    );
    f.no("ws init . v0", "E_GRAPH");
}

#[test]
fn all_sixteen_pair_outputs_survive_serialization() {
    let f = Fixture::new();
    let mut graph =
        String::from("package source\npackage ledger source\nroot ledger\noutput source");
    let mut src = String::from("module app; fn main()->Bool{return true;}\n");
    let mut expected = Vec::new();
    for i in 0..16i64 {
        let (a, b) = (i64::MIN + i, i64::MAX - i);
        graph += &format!(" f{i}:Pair");
        src += &format!("fn f{i}()->Pair {{return native.pair({a},{b});}}\n");
        expected.push(format!(r#""f{i}":{{"first":{a},"second":{b}}}"#));
    }
    f.write("deep.ws", &graph);
    f.write("packages/source/app.deep", &src);
    f.write(
        "packages/ledger/app.deep",
        "module app; fn main()->Pair{return deps.source__f15();}",
    );
    for p in ["source", "ledger"] {
        f.write(
            &format!("packages/{p}/checks.deep"),
            "module checks; fn test_ok()->Bool{return true;}",
        );
    }
    let fields = expected.join(",");
    let result = r#""value":{"first":-9223372036854775793,"second":9223372036854775792}"#;
    for cmd in ["ws init . v0", "ws run .", "ws audit ."] {
        f.ok(cmd, &[&fields, result]);
    }
}

#[test]
fn exported_functions_are_executed_even_when_not_referenced() {
    let f = Fixture::new();
    f.write(
        "deep.ws",
        "package source\noutput source discount:I64\nroot source\n",
    );
    f.write(
        "packages/source/checks.deep",
        "module checks; fn test_active()->Bool {return app.main();}",
    );
    f.write(
        "packages/source/app.deep",
        "module app; fn main()->Bool{return true;} fn discount(n:I64)->I64{return n;}",
    );
    f.no("ws init . v0", "E_GRAPH");
    f.write("packages/source/app.deep","module app; fn main()->Bool{return true;} fn discount()->I64 ensures result>=0; {return 7;}");
    f.ok("ws init . v0", &[r#""value":true"#, r#""discount":7"#]);
    f.write("bad.body", "{return -1;}");
    f.run(
        "ws patch . v0 bad source.app.discount bad.body",
        false,
        &["E_ENSURES", "app.discount"],
    );
    f.ok("ws audit .", &[r#""discount":7"#, r#""version":"v0""#]);
}

#[test]
fn extrema_and_bool_main_roundtrip_without_output_directives() {
    let f = Fixture::new();
    f.write(
        "deep.ws",
        "package data\npackage active data\nroot active\n",
    );
    f.write("packages/data/app.deep","module app; fn main()->Pair{return native.pair(-9223372036854775808,9223372036854775807);}");
    f.write(
        "packages/data/checks.deep",
        "module checks; fn test_ok()->Bool{return true;}",
    );
    f.write("packages/active/app.deep","module app; fn main()->Bool{return native.first(deps.data())==-9223372036854775808 && native.second(deps.data())==9223372036854775807;}");
    f.write(
        "packages/active/checks.deep",
        "module checks; fn test_ok()->Bool{return app.main();}",
    );
    f.ok("ws init . v0", &[r#""value":true"#]);
    f.ok(
        "ws run .",
        &[r#""data":{"first":-9223372036854775808,"second":9223372036854775807}"#],
    );
    f.ok("ws audit .", &[r#""evidence_match":true"#]);
}
