use deep::Repository;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};
const EXE: &str = env!("CARGO_BIN_EXE_deep");
struct Lab(PathBuf);
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Lab {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "deep-lab-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn write(&self, name: &str, value: &str) {
        let p = self.0.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, value).unwrap()
    }
    fn cmd(&self, args: &str, expected: &str) -> String {
        let out = Command::new(EXE)
            .current_dir(&self.0)
            .args(args.split_whitespace())
            .output()
            .unwrap();
        let line = String::from_utf8(out.stdout).unwrap();
        assert_eq!(line.lines().count(), 1, "{args}: {line}");
        assert_eq!(out.status.success(), expected == "ok", "{args}: {line}");
        assert!(line.contains(expected), "{args}: {line}");
        line
    }
    fn init(&self) {
        self.write(
            "app.deep",
            r#"module app;
            fn echo(line:Text)->Text{assert line!="STOP";return line;}
            fn tally(state:Text,line:Text)->Text{
                var n=0;
                if state!=""{n=Text.parse_i64(state);}
                return Text.from_i64(n+Text.parse_i64(line));
            }
            fn main()->I64{return 1;}"#,
        );
        self.write(
            "checks.deep",
            "module checks;fn test_a()->Bool{return app.main()==1;}",
        );
        self.cmd("init . v0", "ok");
    }
}
#[test]
fn async_ordered_stateful_cancelled_and_collision_safe() {
    let d = Lab::new();
    d.init();
    let repo = Repository::open(&d.0, Path::new(EXE)).unwrap();
    let rows = (0..401).map(|i| format!("客户{i}\r\n")).collect::<String>();
    d.write("in", &rows);
    d.write("num", "1\n2\n3");
    let start = |file: &str| {
        repo.spawn_task("v0", "app.echo", &d.0.join("in"), &d.0.join(file), 3)
            .unwrap()
    };
    let a = start("out");
    let b = repo
        .spawn_fold("v0", "app.tally", &d.0.join("num"), &d.0.join("s1"), None)
        .unwrap();
    let c = start("cancel");
    c.cancel();
    assert!(a.wait().unwrap().contains(r#""rows":401"#));
    b.wait().unwrap();
    assert!(c.wait().unwrap_err().contains("E_CANCELLED"));
    assert!(!d.0.join("cancel").exists());
    assert_eq!(
        fs::read_to_string(d.0.join("out")).unwrap(),
        (0..401)
            .map(|i| format!("\"客户{i}\"\n"))
            .collect::<String>()
    );
    assert!(start("out").wait().unwrap_err().contains("E_EXISTS"));
    d.cmd("fold . v0 app.tally num s2 s1", "ok");
    assert_eq!(fs::read_to_string(d.0.join("s2")).unwrap(), "12");
    let x = start("same");
    let y = start("same");
    let results = [x.wait(), y.wait()];
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert!(results.iter().any(|r| r
        .as_ref()
        .is_err_and(|e| e.contains("E_EXISTS") || e.contains("E_BUSY"))));
}

#[test]
fn failed_batch_has_no_partial_file() {
    let d = Lab::new();
    d.init();
    d.write("bad", &("ok\n".repeat(101) + "STOP\nlast"));
    let error = d.cmd("task . v0 app.echo bad output 4", "E_ASSERT");
    assert!(error.contains(r#""row":102,"#), "{error}");
    assert!(!d.0.join("output").exists());
    d.write("long", &"a".repeat(4097));
    d.cmd("task . v0 app.echo long output 1", "E_LIMIT");
    d.write("empty", "");
    d.cmd("task . v0 app.tally empty output", "E_TYPE");
    d.cmd("task . v0 app.echo empty output 0", "E_USAGE");
    d.cmd(
        "--backend native task . v0 app.echo empty output",
        "E_POLICY",
    );
    d.cmd("task . v0 app.echo empty output 1", "ok");
    assert_eq!(fs::read(d.0.join("output")).unwrap().len(), 0);
    assert!(!fs::read_dir(&d.0).unwrap().any(|e| e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".deep-task-")));
}

#[test]
fn transitive_package_lock_is_checked_before_build() {
    let d = Lab::new();
    d.write("deep.pkg", "package main 1.0.0\nuse alpha 1.0.0");
    d.write(
        "src/app.deep",
        "module app;fn main()->I64{return alpha.cost();}",
    );
    d.write(
        "src/checks.deep",
        "module checks;fn test_a()->Bool{return app.main()==2;}",
    );
    d.write(
        "deps/alpha/1.0.0/deep.pkg",
        "package alpha 1.0.0\nuse beta 1.0.0",
    );
    d.write(
        "deps/alpha/1.0.0/src/alpha.deep",
        "module alpha;fn cost()->I64{return beta.cost();}",
    );
    let manifest = "deps/beta/1.0.0/deep.pkg";
    d.write(manifest, "package beta 1.0.0");
    d.write(
        "deps/beta/1.0.0/src/beta.deep",
        "module beta;fn cost()->I64{return 2;}",
    );
    d.cmd("pkg check .", "E_LOCKFILE");
    assert!(d.cmd("pkg lock .", "ok").contains(r#""packages":3"#));
    d.cmd("pkg build . out v0", "ok");
    d.cmd("audit out", "ok");
    d.write(
        "deps/beta/1.0.0/src/beta.deep",
        "module beta;fn cost()->I64{return 3;}",
    );
    d.cmd("pkg build . out2 v0", "E_LOCKFILE");
    assert!(!d.0.join("out2").exists());
    d.write(manifest, "package beta 1.0.0\nuse alpha 1.0.0");
    d.cmd("pkg tree .", "E_PACKAGE");
    d.write(manifest, "package beta 1.0.0\nuse ../foreign 1.0.0");
    d.cmd("pkg lock .", "E_PACKAGE");
    d.write(manifest, "package beta 1.0.0");
    d.write(
        "deep.pkg",
        "package main 1.0.0\nuse alpha 1.0.0\nuse beta 1.1.0",
    );
    d.cmd("pkg lock .", "E_PACKAGE");
}

#[test]
fn workspace_tasks_use_the_matching_upstream_release() {
    let d = Lab::new();
    d.write("deep.ws", "package cost\npackage api cost\nroot api\n");
    let rule = "module app;fn main()->I64{return 2;}";
    d.write("packages/cost/app.deep", rule);
    d.write("packages/api/app.deep","module app;fn main()->I64{return deps.cost();} fn price(s:Text)->I64{return Text.parse_i64(s)*deps.cost();}");
    for p in ["api", "cost"] {
        d.write(
            &format!("packages/{p}/checks.deep"),
            "module checks;fn test_ok()->Bool{return app.main()>0;}",
        );
    }
    d.cmd("ws lock .", "ok");
    d.cmd("ws check-lock .", "ok");
    d.write("packages/cost/app.deep", &format!("{rule} "));
    d.cmd("ws init . no --locked", "E_LOCKFILE");
    assert!(!d.0.join(".deep-work/HEAD").exists());
    d.write("packages/cost/app.deep", rule);
    d.cmd("ws init . v0 --locked", "ok");
    d.write("amounts", "2\n5");
    d.write("rate.body", "{return 4;}");
    d.cmd("ws patch . v0 v1 cost.app.main rate.body", "ok");
    d.cmd("ws task . v1 api.app.price amounts after 1", "ok");
    d.cmd("ws task . v0 api.app.price amounts before 1", "ok");
    assert_eq!(fs::read_to_string(d.0.join("after")).unwrap(), "8\n20\n");
    assert_eq!(fs::read_to_string(d.0.join("before")).unwrap(), "4\n10\n");
}
