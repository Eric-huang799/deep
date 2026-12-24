//! Option/Result port aliases and direct invocation of released functions.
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
            "deep-typeports-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn warehouse() -> Self {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/warehouse-ws");
        let f = Self::new();
        for name in ["deep.ws", "deep.ws.lock", "reduced.body", "tier.body", "bad.body"] {
            fs::copy(source.join(name), f.0.join(name)).unwrap();
        }
        for p in ["tax", "stock", "billing", "orders", "orders2", "desk"] {
            for name in ["app", "checks"] {
                let file = format!("packages/{p}/{name}.deep");
                f.write(&file, &fs::read_to_string(source.join(&file)).unwrap());
            }
        }
        f
    }
    fn option_result() -> Self {
        let f = Self::new();
        f.write(
            "deep.ws",
            "record Item@1 sku:Text count:I64\n\
             record Problem@1 code:I64 message:Text\n\
             type MaybeItem@1 = Option<Item@1>\n\
             type Outcome@1 = Result<Item@1,Problem@1>\n\
             package src\npackage root src\n\
             output src maybe:MaybeItem@1 empty:MaybeItem@1 outcome:Outcome@1 passed:Outcome@1\n\
             root root\n",
        );
        f.write(
            "packages/src/app.deep",
            "module app;\n\
             record Item { sku: Text, count: I64 }\n\
             record Problem { code: I64, message: Text }\n\
             type MaybeItem = Option<Item>;\n\
             type Outcome = Result<Item, Problem>;\n\
             fn maybe() -> MaybeItem { return MaybeItem.some(Item(\"x\", 2)); }\n\
             fn empty() -> MaybeItem { return MaybeItem.none(); }\n\
             fn outcome() -> Outcome { return Outcome.err(Problem(7, \"bad\")); }\n\
             fn passed() -> Outcome { return Outcome.ok(Item(\"y\", 5)); }\n\
             fn main() -> I64 { return 3; }\n",
        );
        f.write(
            "packages/src/checks.deep",
            "module checks;\n\
             fn test_options() -> Bool {\n\
                 return app.maybe().is_some && app.maybe().value.count == 2 && app.empty().is_none\n\
                     && app.outcome().is_err && app.outcome().error.code == 7\n\
                     && app.passed().is_ok && app.passed().value.sku == \"y\";\n\
             }\n",
        );
        f.write(
            "packages/root/app.deep",
            "module app;\n\
             fn main() -> I64 {\n\
                 let a = deps.src__maybe();\n\
                 let b = deps.src__empty();\n\
                 let c = deps.src__outcome();\n\
                 let d = deps.src__passed();\n\
                 var total = 0;\n\
                 if a.is_some { total = total + a.value.count; }\n\
                 if b.is_none { total = total + 1; }\n\
                 if c.is_err { total = total + c.error.code; }\n\
                 if d.is_ok { total = total + d.value.count; }\n\
                 return total;\n\
             }\n",
        );
        f.write(
            "packages/root/checks.deep",
            "module checks;\n\
             fn test_read() -> Bool {\n\
                 return deps.src__maybe().value.sku == \"x\" && deps.src__outcome().error.message == \"bad\"\n\
                     && deps.src__passed().value.count == 5 && deps.src__empty().is_none;\n\
             }\n",
        );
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
fn option_and_result_ports_round_trip_through_the_workspace() {
    let f = Fixture::option_result();
    let first = f.ok(
        "ws init . v0",
        &[
            r#""value":15"#,
            r#""maybe":{"some":{"sku":"x","count":2}}"#,
            r#""empty":{"none":true}"#,
            r#""outcome":{"err":{"code":7,"message":"bad"}}"#,
            r#""passed":{"ok":{"sku":"y","count":5}}"#,
            r#""verified":2"#,
        ],
    );
    let state = first
        .split("\"state\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_string();
    // Full re-verification and the recorded evidence agree.
    f.ok("ws audit . v0", &[r#""evidence_match":true"#, r#""value":15"#]);
    // Export/import preserves the extended port types and their values.
    f.ok("ws export . v0 snapshot", &[r#""packages":2"#]);
    let imported = Fixture::new();
    copy_tree(&f.0.join("snapshot"), &imported.0);
    let reply = imported.ok(
        "ws init . imported",
        &[
            r#""value":15"#,
            r#""maybe":{"some":{"sku":"x","count":2}}"#,
            r#""passed":{"ok":{"sku":"y","count":5}}"#,
        ],
    );
    assert!(reply.contains(&format!("\"state\":\"{state}\"")));
    imported.ok("ws invoke . imported src.app.passed", &[
        r#""value":{"ok":{"sku":"y","count":5}}"#,
    ]);
}

fn copy_tree(source: &Path, target: &Path) {
    fs::create_dir_all(target).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap();
        if path.is_dir() {
            copy_tree(&path, &target.join(name));
        } else {
            fs::copy(&path, target.join(name)).unwrap();
        }
    }
}

#[test]
fn option_result_shapes_must_match_the_producer() {
    // The manifest says Option<Problem> but the producer's alias holds Item.
    for (manifest_type, producer_type, body) in [
        ("type Maybe@1 = Option<Problem@1>", "type Maybe = Option<Item>;", "Maybe.none()"),
        ("type Maybe@1 = Result<Item@1,Problem@1>", "type Maybe = Option<Item>;", "Maybe.none()"),
        ("type Maybe@1 = Option<Missing@1>", "type Maybe = Option<Item>;", "Maybe.none()"),
        ("type Maybe@1 = Option<Item@1>", "type Maybe = Option<Problem>;", "Maybe.none()"),
        (
            "type Maybe@1 = Option<Item@1>",
            "type Maybe = Result<Item, Problem>;",
            "Maybe.err(Problem(0))",
        ),
    ] {
        let f = Fixture::new();
        f.write(
            "deep.ws",
            &format!(
                "record Item@1 sku:Text\nrecord Problem@1 code:I64\n\
                 {manifest_type}\npackage src\npackage root src\n\
                 output src maybe:Maybe@1\nroot root\n"
            ),
        );
        f.write(
            "packages/src/app.deep",
            &format!(
                "module app;\n\
                 record Item {{ sku: Text }}\nrecord Problem {{ code: I64 }}\n\
                 {producer_type}\n\
                 fn maybe() -> Maybe {{ return {body}; }}\n\
                 fn main() -> I64 {{ return 1; }}\n"
            ),
        );
        f.write(
            "packages/src/checks.deep",
            "module checks;\nfn test_maybe() -> Bool { return app.maybe() == app.maybe(); }\n",
        );
        f.write(
            "packages/root/app.deep",
            "module app;\nfn main() -> I64 { return 1; }\n",
        );
        f.write(
            "packages/root/checks.deep",
            "module checks;\nfn test_dep() -> Bool { return deps.src__maybe() == deps.src__maybe(); }\n",
        );
        f.no("ws init . v0", "E_GRAPH");
    }
}

#[test]
fn invoke_runs_parameterised_functions_with_upstream_values() {
    let f = Fixture::warehouse();
    f.ok("ws init . v0", &[r#""value":3375"#]);
    // Text arguments use the same text: prefix as the ordinary invoke command.
    f.ok(
        "ws invoke . v0 stock.app.parse text:bolt|4|275",
        &[
            r#""package":"stock""#,
            r#""entry":"app.parse""#,
            r#""value":{"ok":{"sku":"BOLT","count":4,"unit":275}}"#,
        ],
    );
    f.ok(
        "ws invoke . v0 stock.app.parse text:bad",
        &[r#""value":{"err":"expected SKU|quantity|unit cents"}"#],
    );
    f.ok("ws invoke . v0 tax.app.rate", &[r#""value":10"#]);
    // The state digest is not altered by invocation and the release remains.
    let reply = f.ok("ws status .", &[r#""version":"v0""#]);
    assert!(reply.contains("\"packages\":6"));
    // Unknown function, wrong arity and unknown package are rejected.
    f.run("ws invoke . v0 stock.app.nope", false, &[]);
    f.run("ws invoke . v0 tax.app.rate 7", false, &[]);
    f.run("ws invoke . v0 missing.app.main", false, &[]);
}
