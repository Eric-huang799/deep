//! Versioned records, text ports and typed errors across workspace packages.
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
            "deep-records-{}-{}",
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

fn state_of(reply: &str) -> String {
    reply
        .split("\"state\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_string()
}

#[test]
fn records_cross_packages_and_recovery_keeps_the_new_version() {
    let f = Fixture::warehouse();
    let first = f.ok(
        "ws init . v0 --locked",
        &[
            r#""value":3375"#,
            r#""stock":{"item":{"sku":"WIDGET","count":3,"unit":1250},"problem":{"code":1,"message":"invalid number"},"ledger":{"sku":"WIDGET","quantity":3}}"#,
            r#""billing":{"quote":{"gross":3750,"reserve":375}}"#,
            r#""orders":{"order":{"sku":"WIDGET","count":3,"gross":3750,"reserve":375,"available":3375},"error":{"code":1,"message":"invalid number"}}"#,
            r#""orders2":{"order":{"sku":"WIDGET","count":3,"gross":3750,"reserve":375,"available":3375,"tier":"standard"}}"#,
            r#""desk":{"order":{"sku":"WIDGET","count":3,"gross":3750,"reserve":375,"available":3375,"tier":"standard"}}"#,
            r#""verified":6"#,
        ],
    );
    let v0 = state_of(&first);
    let second = f.ok(
        "ws patch . v0 v1 billing.app.quote reduced.body",
        &[
            r#""value":3563"#,
            r#""quote":{"gross":3750,"reserve":187}"#,
            r#""available":3563"#,
            r#""verified":4"#,
            r#""reused_packages":2"#,
        ],
    );
    assert_ne!(state_of(&second), v0);
    // A merge based on v0 keeps the v1 change and adds the new tier text.
    let third = f.ok(
        "ws merge . v0 v2 orders2.app.order tier.body",
        &[
            r#""value":3563"#,
            r#""tier":"preferred""#,
            r#""reserve":187"#,
            r#""rebased":true"#,
            r#""verified":2"#,
        ],
    );
    assert_ne!(state_of(&third), state_of(&second));
    // A reserve above gross is rejected by the frozen billing check.
    f.no("ws patch . v2 blocked billing.app.quote bad.body", "E_TEST");
    f.ok("ws status .", &[r#""version":"v2""#]);
    // Rolling the billing function back keeps the newer tier field.
    let restored = f.ok(
        "ws rollback . v2 v3 v0 billing.app.quote",
        &[
            r#""value":3375"#,
            r#""reserve":375"#,
            r#""tier":"preferred""#,
            r#""verified":4"#,
        ],
    );
    f.ok("ws audit . v3", &[r#""evidence_match":true"#]);
    // Export carries the record declarations; import reproduces the state.
    let snapshot = f.0.join("snapshot");
    f.ok("ws export . v3 snapshot", &[r#""packages":6"#]);
    assert!(snapshot.join("deep.ws").is_file());
    let imported = Fixture::new();
    copy_tree(&snapshot, &imported.0);
    let reply = imported.ok(
        "ws init . imported",
        &[r#""value":3375"#, r#""tier":"preferred""#],
    );
    assert_eq!(state_of(&reply), state_of(&restored));
    imported.ok("ws audit . imported", &[r#""evidence_match":true"#]);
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
fn text_ports_keep_spaces_delimiters_and_empty_values() {
    let f = Fixture::new();
    f.write(
        "deep.ws",
        "package source\npackage root source\noutput source note:Text tag:Text\nroot root\n",
    );
    f.write(
        "packages/source/app.deep",
        "module app;\n\nfn note() -> Text { return \"a | b\\nc 零件\"; }\nfn tag() -> Text { return \"\"; }\nfn main() -> I64 { return 1; }\n",
    );
    f.write(
        "packages/source/checks.deep",
        "module checks;\nfn test_note() -> Bool { return app.note().len > 0 && Text.contains(app.note(), \"|\"); }\n",
    );
    f.write(
        "packages/root/app.deep",
        "module app;\nfn fused() -> Text { return Text.concat(deps.source__note(), deps.source__tag()); }\nfn main() -> I64 { return 2; }\n",
    );
    f.write(
        "packages/root/checks.deep",
        "module checks;\nfn test_copy() -> Bool { return Text.contains(deps.source__note(), \"零件\") && deps.source__tag().len == 0; }\n",
    );
    let first = f.ok(
        "ws init . v0",
        &[
            r#""value":2"#,
            r#""note":"a | b\u000ac 零件""#,
            "\"tag\":\"\"",
        ],
    );
    f.ok("ws audit . v0", &[r#""evidence_match":true"#]);
    f.ok("ws run .", &[&format!("\"state\":\"{}\"", state_of(&first))]);
    // Editing the import manifest after init cannot change the frozen schema.
    f.write(
        "deep.ws",
        "package source\npackage root source\noutput source note:I64\nroot root\n",
    );
    f.ok("ws audit . v0", &[r#""evidence_match":true"#]);
}

#[test]
fn record_schema_errors_are_reported_at_init() {
    let base = |record: &str, source: &str, checks: &str, root: &str, root_checks: &str| {
        let f = Fixture::new();
        f.write(
            "deep.ws",
            &format!("{record}package source\npackage root source\noutput source item:Item@1\nroot root\n"),
        );
        f.write("packages/source/app.deep", source);
        f.write("packages/source/checks.deep", checks);
        f.write("packages/root/app.deep", root);
        f.write("packages/root/checks.deep", root_checks);
        f
    };
    let source = "module app;\nrecord Item { sku: Text, count: I64 }\nfn item() -> Item { return Item(\"x\", 1); }\nfn main() -> I64 { return 1; }\n";
    let checks = "module checks;\nfn test_item() -> Bool { return app.item().count == 1; }\n";
    let root = "module app;\nfn main() -> I64 { return deps.source__item().count; }\n";
    let root_checks = "module checks;\nfn test_dep() -> Bool { return deps.source__item().sku == \"x\"; }\n";
    // Missing record declarations, a wrong field type in the manifest and a
    // producer type that disagrees with the manifest all fail the baseline.
    let f = base("", source, checks, root, root_checks);
    f.no("ws init . v0", "E_GRAPH");
    let f = base(
        "record Item@1 sku:Text count:Bool\n",
        source,
        checks,
        root,
        root_checks,
    );
    f.no("ws init . v0", "E_GRAPH");
    let f = base(
        "record Item@1 sku:Text\n",
        source,
        checks,
        root,
        root_checks,
    );
    f.no("ws init . v0", "E_GRAPH");
    let f = base(
        "record Item@1 sku:Text count:I64\n",
        "module app;\nrecord Item { sku: I64, count: I64 }\nfn item() -> Item { return Item(1, 1); }\nfn main() -> I64 { return 1; }\n",
        checks,
        root,
        root_checks,
    );
    f.no("ws init . v0", "E_GRAPH");
    // A valid pair of declarations is accepted and emits the consumer type.
    let f = base(
        "record Item@1 sku:Text count:I64\n",
        source,
        checks,
        root,
        root_checks,
    );
    f.ok(
        "ws init . v0",
        &[r#""source":{"item":{"sku":"x","count":1}}"#, r#""value":1"#],
    );
    // A second version of the same record name is a distinct type. The root
    // package can read both without confusing the two declarations.
    let f = Fixture::new();
    f.write(
        "deep.ws",
        "record Item@1 sku:Text count:I64\nrecord Item@2 sku:Text count:I64 unit:I64\npackage old\npackage new\npackage root old new\noutput old item:Item@1\noutput new item:Item@2\nroot root\n",
    );
    f.write(
        "packages/old/app.deep",
        "module app;\nrecord Item { sku: Text, count: I64 }\nfn item() -> Item { return Item(\"x\", 1); }\nfn main() -> I64 { return 1; }\n",
    );
    f.write(
        "packages/old/checks.deep",
        "module checks;\nfn test_item() -> Bool { return app.item().count == 1; }\n",
    );
    f.write(
        "packages/new/app.deep",
        "module app;\nrecord Item { sku: Text, count: I64, unit: I64 }\nfn item() -> Item { return Item(\"x\", 2, 300); }\nfn main() -> I64 { return 2; }\n",
    );
    f.write(
        "packages/new/checks.deep",
        "module checks;\nfn test_item() -> Bool { return app.item().unit == 300; }\n",
    );
    f.write(
        "packages/root/app.deep",
        "module app;\nfn main() -> I64 { let a = deps.old__item(); let b = deps.new__item(); return a.count + b.count; }\n",
    );
    f.write(
        "packages/root/checks.deep",
        "module checks;\nfn test_both() -> Bool { return deps.old__item().count == 1 && deps.new__item().unit == 300; }\n",
    );
    f.ok(
        "ws init . v0",
        &[
            r#""value":3"#,
            r#""old":{"item":{"sku":"x","count":1}}"#,
            r#""new":{"item":{"sku":"x","count":2,"unit":300}}"#,
        ],
    );
    f.ok("ws audit . v0", &[r#""evidence_match":true"#]);
}
