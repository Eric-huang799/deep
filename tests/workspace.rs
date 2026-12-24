//! All operations use a new process. Source fixtures deliberately share a
//! transitive input, so mistakes in either traversal or publication are visible.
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
        let tmp = std::env::var_os("DEEP_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        fs::create_dir_all(&tmp).unwrap();
        let dir = tmp.canonicalize().unwrap().join(format!(
            "deep-graph-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let lab = Self(dir);
        lab.write("deep.ws","package out lhs rhs\npackage rhs shared\npackage shared\npackage lhs shared\nroot out\n");
        for (p,src,test) in [
            ("shared","fn a()->I64 ensures result>0; {return 1;} fn b()->I64{return 2;} fn main()->I64{return a()+b();}","app.main()>0"),
            ("lhs","fn main()->I64{return deps.shared()*2;}","app.main()>0"),
            ("rhs","fn main()->I64{return deps.shared()+3;}","app.main()>0"),
            ("out","fn main()->I64{return deps.lhs()+deps.rhs();}","app.main()<=24"),
        ]{
            fs::create_dir_all(lab.0.join("packages").join(p)).unwrap();
            lab.write(&format!("packages/{p}/app.deep"),&format!("module app; {src}"));
            lab.write(&format!("packages/{p}/checks.deep"),&format!("module checks; fn test_range()->Bool {{return {test};}}"));
        }
        for n in 0..=9 {
            lab.write(&format!("{n}.body"), &format!("{{return {n};}}"));
        }
        lab
    }
    fn write(&self, p: &str, s: &str) {
        fs::write(self.0.join(p), s).unwrap();
    }
    fn call(&self, cmd: &str, success: bool, fields: &[&str]) -> String {
        let result = Command::new(env!("CARGO_BIN_EXE_deep"))
            .current_dir(&self.0)
            .args(cmd.split_ascii_whitespace())
            .output()
            .unwrap();
        let text = String::from_utf8(result.stdout).unwrap();
        assert_eq!(result.status.success(), success, "{cmd} {text}");
        assert_eq!(text.lines().count(), 1);
        for part in fields {
            assert!(text.contains(part), "{cmd} {part} {text}");
        }
        text
    }
    fn ok(&self, cmd: &str, fields: &[&str]) -> String {
        self.call(cmd, true, fields)
    }
    fn no(&self, cmd: &str, code: &str) {
        let h = self.0.join(".deep-work/HEAD");
        let before = fs::read(&h).ok();
        self.call(cmd, false, &[code]);
        assert_eq!(before, fs::read(h).ok());
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn diamond_restores_and_audits_releases() {
    let d = Lab::new();
    let first = d.ok("ws init . start", &[r#""value":12,"#, r#""verified":4"#]);
    let key = first
        .split("\"state\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    d.write("deep.ws", "broken");
    d.write("packages/shared/app.deep", "broken");
    d.ok("ws run .", &[r#""compiled":0,"#, key]);
    d.ok("ws impact . lhs.app.main", &[r#""affected":["lhs","out"]"#]);
    d.ok(
        "ws patch . start A shared.app.a 3.body",
        &[r#""value":18,"#],
    );
    d.no("ws patch . start X shared.app.b 4.body", "E_STALE");
    d.no("ws merge . start X shared.app.a 4.body", "E_CONFLICT");
    d.ok(
        "ws merge . start B shared.app.b 4.body",
        &[r#""rebased":true"#, r#""value":24,"#],
    );
    d.ok("ws rollback . B C start shared.app.a", &[r#""value":18,"#]);
    d.ok("ws body . shared.app.b", &["{return 4;}"]);
    d.ok("ws rollback . C D start shared.app", &[key]);
    d.ok(
        "ws patch . D E lhs.app.main 3.body",
        &[r#""value":9,"#, r#""verified":2,"#],
    );
    d.ok("ws rollback . E F start lhs", &[key]);
    d.ok("ws rollback . F G B", &[r#""value":24,"#]);
    d.ok("ws audit . start", &[key, r#""evidence_match":true"#]);
    d.ok("ws evidence . shared B", &["not_proven", "test_range"]);
    d.ok("ws export . start fresh", &[key]);
    d.no("ws export . B fresh", "E_IO");
    d.ok("ws init fresh imported", &[key]);
    d.ok("ws checkpoint .", &["written"]);
    d.ok("ws index-info .", &[r#""indexed":8,"#]);
    d.ok("ws index-info . --full", &[r#""loose":8,"#]);
    d.ok("ws patch . G H shared.app.b 1.body", &[r#""value":15,"#]);
    d.ok("ws index-info .", &[r#""indexed":8,"#, r#""loose":1,"#]);
}
#[test]
fn failed_downstream_and_candidate_cannot_publish() {
    let d = Lab::new();
    d.no("--backend vm ws init . start", "E_POLICY");
    d.ok("ws init . start", &[]);
    let out = d.call(
        "ws patch . start X shared.app.a 9.body",
        false,
        &["E_TEST", r#""package":"out""#],
    );
    assert!(out.contains("test_range"));
    d.ok("ws status .", &[r#""version":"start""#]);
    d.no("ws patch . start X shared.app.a 0.body", "E_ENSURES");
    d.no(
        "ws patch . start X shared.checks.test_range 1.body",
        "E_FROZEN",
    );
    d.no("ws patch . start X lhs.deps.shared 1.body", "E_FROZEN");
    d.write("app.deep", "module app; fn main()->I64{return 7;}");
    d.no("ws replace . start X shared.app app.deep", "E_FROZEN");
    d.write(
        "app.deep",
        "module app; fn a()->I64{return 2;} fn b()->I64{return 3;} fn main()->I64{return 4;}",
    );
    d.no("ws replace . start X shared.app app.deep", "E_FROZEN");
    d.no("ws merge . missing X shared.app.a 2.body", "E_VERSION");
    d.no("ws patch . start start shared.app.a 2.body", "E_LABEL");
    d.ok("ws audit .", &[r#""value":12,"#]);
}
#[test]
fn graph_rejects_cycles_aliases_missing_edges_and_reserved_sources() {
    let d = Lab::new();
    for graph in [
        "package a b\npackage b a\nroot a",
        "package a b\nroot a",
        "package a\npackage A a\nroot A",
        "package a\npackage b\nroot a",
        "package a\npackage b a a\nroot b",
        "package a\nroot a\nroot a",
    ] {
        d.write("deep.ws", graph);
        d.no("ws init . v0", "E_GRAPH");
    }
    d.write("deep.ws", "package shared\nroot shared");
    d.write(
        "packages/shared/deps.deep",
        "module deps; fn broken()->I64{return 2;}",
    );
    d.no("ws init . v0", "E_FROZEN");
    fs::remove_file(d.0.join("packages/shared/deps.deep")).unwrap();
    d.write(
        "packages/shared/app.deep",
        "module app; fn main()->F32x4{return native.f32x4(1,2,3,4);}",
    );
    d.write(
        "packages/shared/checks.deep",
        "module checks; fn test_ok()->Bool{return true;}",
    );
    d.no("ws init . v0", "E_GRAPH");
}
#[test]
fn cache_damage_cannot_degrade_checks_and_audit_detects_record_damage() {
    let d = Lab::new();
    d.ok("ws init . v0", &[]);
    for f in fs::read_dir(d.0.join(".deep-work/cache")).unwrap() {
        let p = f.unwrap().path();
        if p.is_file() {
            fs::write(&p, b"truncated").unwrap();
        }
    }
    d.ok("ws run .", &[r#""value":12,"#]);
    d.ok("ws run .", &[r#""compiled":0,"#]);
    d.no("ws patch . v0 no shared.app.a 9.body", "E_TEST");
    let ev = d.ok("ws evidence . out", &[]);
    let id = ev
        .split("\"evidence_id\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    d.write(&format!(".deep-work/objects/{id}"), "invalid");
    d.no("ws audit .", "E_INTEGRITY");
}

#[test]
fn batches_publish_the_union_and_reject_partial_edits() {
    let d = Lab::new();
    let start = d.ok("ws init . v0", &[r#""value":12,"#]);
    d.write("mix.plan", "lhs.app.main 3.body\nrhs.app.main 4.body\n");
    d.ok(
        "ws batch . v0 v1 mix.plan",
        &[r#""edits":2"#, r#""verified":3,"#, r#""value":7,"#],
    );
    d.no("ws batch . v0 v2 mix.plan", "E_STALE");
    d.write("bad.plan", "shared.app.a 0.body\nshared.app.b 3.body\n");
    d.no("ws batch . v1 bad bad.plan", "E_ENSURES");
    d.ok("ws body . shared.app.b", &["{return 2;}"]);
    d.write("double.plan", "shared.app.b 1.body\nshared.app.b 3.body\n");
    d.no("ws batch . v1 bad double.plan", "E_PATCH");
    d.write("traversal.plan", "shared.app.a ../1.body");
    d.no("ws batch . v1 bad traversal.plan", "E_PATCH");
    d.write("frozen.plan", "shared.checks.test_range 2.body");
    d.no("ws batch . v1 bad frozen.plan", "E_FROZEN");
    d.write("zero.plan", "");
    d.no("ws batch . v1 bad zero.plan", "E_PATCH");
    let key = start
        .split("\"state\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    d.ok("ws rollback . v1 v2 v0", &[key]);
    d.write("cost.plan", "shared.app.a 5.body\nshared.app.b 5.body");
    d.no("ws batch . v2 bad cost.plan", "E_TEST");
    d.write("ok.plan", "shared.app.a 2.body\nshared.app.b 3.body");
    d.ok(
        "ws batch . v2 v3 ok.plan",
        &[r#""value":18,"#, r#""verified":4,"#],
    );
    d.ok("ws audit . v0", &[key]);
    d.ok("ws index-info .", &[r#""version_count":4,"#]);
}

#[test]
fn serving_rechecks_the_latest_release_and_keeps_rejections_local() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    let d = Lab::new();
    d.ok("ws init . v0", &[]);
    let mut child = Command::new(env!("CARGO_BIN_EXE_deep"))
        .current_dir(&d.0)
        .args(["ws", "serve", "."])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut request = |cmd: &str, fields: &[&str]| {
        writeln!(stdin, "{cmd}").unwrap();
        stdin.flush().unwrap();
        let mut row = String::new();
        stdout.read_line(&mut row).unwrap();
        for f in fields {
            assert!(row.contains(f), "{cmd}: {row}");
        }
        row
    };
    request("run", &[r#""value":12,"#]);
    request("run", &[r#""compiled":0,"#]);
    d.ok("ws patch . v0 v1 shared.app.b 3.body", &[]);
    request("patch v0 late shared.app.a 2.body", &["E_STALE"]);
    request(
        "merge v0 v2 shared.app.a 2.body",
        &[r#""rebased":true"#, r#""value":18,"#],
    );
    request("patch v2 rejected shared.app.a 0.body", &["E_ENSURES"]);
    let small = request("--compact status", &[r#""version":"v2""#]);
    assert!(!small.contains("elapsed_us"));
    request("--full run", &[r#""value":18,"#, "elapsed_us"]);
    request("audit", &[r#""evidence_match":true"#, r#""cache_hits":0,"#]);
    request("patch v2 v3 shared.app.a 3.body", &[r#""value":21,"#]);
    // A source cached by the session cannot hide corrupt on-disk bytes.
    let dir = d.0.join(".deep-work/objects");
    let object = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            fs::read_to_string(p)
                .unwrap()
                .contains("ensures result>0; {return 3;}")
        })
        .unwrap();
    let bytes = fs::read(&object).unwrap();
    fs::write(&object, "broken").unwrap();
    request("rollback v3 rejected v2 shared.app.a", &["E_INTEGRITY"]);
    request("status", &[r#""version":"v3""#]);
    fs::write(&object, bytes).unwrap();
    request("rollback v3 v4 v2 shared.app.a", &[r#""value":18,"#]);
    request("audit", &[r#""evidence_match":true"#]);
    request("quit", &["closed"]);
    assert!(child.wait().unwrap().success());
}

#[test]
fn two_individually_valid_functions_cannot_break_a_shared_test() {
    let d = Lab::new();
    d.ok("ws init . v0", &[]);
    let barrier = std::sync::Barrier::new(2);
    let rows = std::thread::scope(|scope| {
        let mut jobs = Vec::new();
        for (v, func) in [("A", "shared.app.a"), ("B", "shared.app.b")] {
            let p = &d.0;
            let b = &barrier;
            jobs.push(scope.spawn(move || {
                b.wait();
                let out = Command::new(env!("CARGO_BIN_EXE_deep"))
                    .current_dir(p)
                    .args(["ws", "merge", ".", "v0", v, func, "5.body"])
                    .output()
                    .unwrap();
                String::from_utf8(out.stdout).unwrap()
            }));
        }
        jobs.into_iter()
            .map(|job| job.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        rows.iter()
            .filter(|r| r.contains("E_TEST") && r.contains(r#""package":"out""#))
            .count(),
        1,
        "{rows:?}"
    );
    assert_eq!(
        rows.iter().filter(|r| r.contains(r#""ok":true"#)).count(),
        1,
        "{rows:?}"
    );
    d.ok("ws index-info .", &[r#""version_count":2,"#]);
    d.ok("ws audit .", &["evidence_match"]);
}
