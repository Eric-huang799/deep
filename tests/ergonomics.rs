//! Agent-facing ergonomics: method calls, full-function patches, receipt
//! projection, nested record ports and evidence without compiler versions.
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
            "deep-ergo-{}-{}",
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
    fn nested() -> Self {
        let f = Self::new();
        f.write(
            "deep.ws",
            "record Address@1 city:Text zip:I64\n\
             record Person@1 name:Text address:Address@1\n\
             record Team@1 lead:Person@1 members:I64\n\
             package src\npackage root src\n\
             output src person:Person@1 team:Team@1\nroot root\n",
        );
        f.write(
            "packages/src/app.deep",
            "module app;\n\
             record Address { city: Text, zip: I64 }\n\
             record Person { name: Text, address: Address }\n\
             record Team { lead: Person, members: I64 }\n\
             fn person() -> Person { return Person(\"Ann\", Address(\"上海\", 200000)); }\n\
             fn team() -> Team { return Team(Person(\"Bo\", Address(\"Paris\", 75001)), 3); }\n\
             fn main() -> I64 { return 7; }\n",
        );
        f.write(
            "packages/src/checks.deep",
            "module checks;\n\
             fn test_nested() -> Bool { return app.person().address.city == \"上海\" && app.team().lead.address.zip == 75001; }\n",
        );
        f.write(
            "packages/root/app.deep",
            "module app;\n\
             fn main() -> I64 { return deps.src__person().address.zip + deps.src__team().members; }\n",
        );
        f.write(
            "packages/root/checks.deep",
            "module checks;\n\
             fn test_nested() -> Bool { return deps.src__team().lead.address.zip == 75001 && deps.src__person().name == \"Ann\"; }\n",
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
fn method_calls_read_like_typed_operations() {
    let f = Fixture::new();
    f.write(
        "m.deep",
        "module m;\n\
         type Rows = List<Text, 8>;\n\
         type Counts = Map<Text, I64, 8>;\n\
         type Maybe = Option<I64>;\n\
         fn main() -> I64 {\n\
             let s = \" a | b \";\n\
             let t = s.trim();\n\
             assert t == \"a | b\";\n\
             assert s.contains(\"|\");\n\
             assert s.len == 7;\n\
             var rows = Rows.empty();\n\
             rows = rows.push(\"x\");\n\
             rows = rows.push(\"y\");\n\
             assert rows.contains(\"x\");\n\
             let counts = Counts.empty().put(\"k\", 2);\n\
             assert counts.get_or(\"k\", 0) == 2;\n\
             return rows.len + counts.len + Maybe.some(5).unwrap_or(0);\n\
         }\n",
    );
    f.ok("run m.deep", &[r#""value":8"#]);
    // A method the receiver type does not have is rejected at compile time.
    f.write(
        "bad.deep",
        "module bad;\nfn main() -> I64 { let s = \"x\"; return s.missing(1); }\n",
    );
    let reply = f.run("run bad.deep", false, &[]);
    assert!(
        reply.contains("E_FIELD") || reply.contains("E_UNKNOWN_NAME"),
        "{reply}"
    );
}

#[test]
fn patch_accepts_full_functions_and_rejects_changed_headers() {
    let f = Fixture::warehouse();
    f.ok("ws init . v0", &[r#""value":3375"#]);
    f.write(
        "full.body",
        "fn quote() -> Quote {\n\
             let item = deps.stock__item();\n\
             let gross = item.count * item.unit;\n\
             let rate = deps.tax__rate();\n\
             return Quote(gross, gross * rate / 200);\n\
         }\n",
    );
    f.ok(
        "ws patch . v0 v1 billing.app.quote full.body",
        &[r#""value":3563"#, r#""reserve":187"#],
    );
    // A different signature or contract is refused, and HEAD stays at v1.
    f.write(
        "changed.body",
        "fn quote() -> I64 {\n\
             let item = deps.stock__item();\n\
             return item.count;\n\
         }\n",
    );
    f.no(
        "ws patch . v1 v9 billing.app.quote changed.body",
        "E_PATCH",
    );
    f.ok("ws status .", &[r#""version":"v1""#]);
    // The bare body form still works and replaces the same span.
    f.ok(
        "ws patch . v1 v2 billing.app.quote reduced.body",
        &[r#""value":3563"#],
    );
}

#[test]
fn select_projects_package_maps_without_changing_state() {
    let f = Fixture::warehouse();
    let full = f.ok("ws init . v0", &[r#""value":3375"#]);
    let state = full
        .split("\"state\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_string();
    let g = Fixture::warehouse();
    let projected = g.ok(
        "--compact --select billing,desk ws init . v0",
        &[
            r#""value":3375"#,
            r#""verified":6"#,
            r#""outputs":{"billing":{"quote":{"gross":3750,"reserve":375}},"desk""#,
            r#""desk":{"order":{"sku":"WIDGET","count":3,"gross":3750,"reserve":375,"available":3375,"tier":"standard"}}"#,
        ],
    );
    assert!(projected.contains(&format!("\"state\":\"{state}\"")));
    assert!(!projected.contains("\"stock\":"), "{projected}");
    assert!(!projected.contains("\"orders\":"), "{projected}");
    // Full receipts project values and validated too, while counts stay whole.
    let run = g.ok("--select billing ws run . v0", &[]);
    assert!(run.contains(r#""verified":6"#), "{run}");
    assert!(run.contains(r#""validated":["billing"]"#), "{run}");
    assert!(run.contains(r#""values":{"billing":3750}"#), "{run}");
    assert!(!run.contains(r#""values":{"billing":3750,"desk""#), "{run}");
    // Unknown package names are rejected instead of silently returning empty.
    g.no("--select nope ws status . v0", "E_GRAPH");
}

#[test]
fn nested_records_cross_packages_and_bad_shapes_are_rejected() {
    let f = Fixture::nested();
    let first = f.ok(
        "ws init . v0",
        &[
            r#""value":200003"#,
            r#""person":{"name":"Ann","address":{"city":"上海","zip":200000}}"#,
            r#""team":{"lead":{"name":"Bo","address":{"city":"Paris","zip":75001}},"members":3}"#,
            r#""verified":2"#,
        ],
    );
    f.ok("ws audit . v0", &[r#""evidence_match":true"#]);
    f.ok("ws run .", &[r#""value":200003"#]);
    assert!(first.contains("\"functions\":9"));
    // A nested declaration must match the producer's own record shape.
    let g = Fixture::new();
    g.write(
        "deep.ws",
        "record Address@1 city:I64 zip:I64\n\
         record Person@1 name:Text address:Address@1\n\
         package src\npackage root src\n\
         output src person:Person@1\nroot root\n",
    );
    g.write(
        "packages/src/app.deep",
        "module app;\n\
         record Address { city: Text, zip: I64 }\n\
         record Person { name: Text, address: Address }\n\
         fn person() -> Person { return Person(\"Ann\", Address(\"上海\", 1)); }\n\
         fn main() -> I64 { return 1; }\n",
    );
    g.write(
        "packages/src/checks.deep",
        "module checks;\nfn test_person() -> Bool { return app.person().name == \"Ann\"; }\n",
    );
    g.write(
        "packages/root/app.deep",
        "module app;\nfn main() -> I64 { return 1; }\n",
    );
    g.write(
        "packages/root/checks.deep",
        "module checks;\nfn test_dep() -> Bool { return deps.src__person().name == \"Ann\"; }\n",
    );
    g.no("ws init . v0", "E_GRAPH");
    // Cycles and missing nested declarations are refused before execution.
    for declaration in [
        "record A@1 b:B@1\nrecord B@1 a:A@1",
        "record A@1 b:Missing@1",
        "record A@1 self:A@1",
    ] {
        let h = Fixture::new();
        h.write(
            "deep.ws",
            &format!(
                "{declaration}\npackage src\npackage root src\noutput src a:A@1\nroot root\n"
            ),
        );
        h.write(
            "packages/src/app.deep",
            "module app;\nrecord A { }\nfn a() -> A { return A(); }\nfn main() -> I64 { return 1; }\n",
        );
        h.write(
            "packages/src/checks.deep",
            "module checks;\nfn test_a() -> Bool { return true; }\n",
        );
        h.write(
            "packages/root/app.deep",
            "module app;\nfn main() -> I64 { return 1; }\n",
        );
        h.write(
            "packages/root/checks.deep",
            "module checks;\nfn test_dep() -> Bool { return true; }\n",
        );
        h.no("ws init . v0", "E_GRAPH");
    }
}

#[test]
fn evidence_is_labelled_by_format_not_by_compiler_release() {
    let f = Fixture::warehouse();
    f.ok("ws init . v0", &[r#""value":3375"#]);
    let evidence = f.ok("ws evidence . billing v0", &[r#""evidence":1"#, r#""backend":"verify""#]);
    assert!(!evidence.contains("\"compiler\""), "{evidence}");
    // The same format marker is used by ordinary projects.
    let p = Fixture::new();
    p.write(
        "app.deep",
        "module app;\nfn main() -> I64 { return 1; }\n",
    );
    p.write(
        "checks.deep",
        "module checks;\nfn test_main() -> Bool { return app.main() == 1; }\n",
    );
    p.ok("init . v0", &[r#""version":"v0""#]);
    let evidence = p.ok("evidence .", &[r#""evidence":1"#]);
    assert!(!evidence.contains("\"compiler\""), "{evidence}");
}
