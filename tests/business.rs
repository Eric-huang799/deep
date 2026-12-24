use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};
static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Tmp(PathBuf);
impl Tmp {
    fn new() -> Self {
        let root = std::env::var_os("DEEP_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let path = root.join(format!(
            "business-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn put(&self, name: &str, s: &str) {
        let f = self.0.join(name);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, s).unwrap()
    }
    fn go(&self, cmd: &str, expected: &str) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_deep"))
            .args(cmd.split_whitespace())
            .current_dir(&self.0)
            .output()
            .unwrap();
        let s = String::from_utf8(out.stdout).unwrap();
        assert_eq!(s.lines().count(), 1, "{s}");
        assert!(s.contains(expected), "{cmd}: expected {expected}, got {s}");
        assert_eq!(out.status.success(), !expected.starts_with("E_"), "{s}");
        s
    }
    fn cart(&self) {
        for f in [
            "app.deep",
            "checks.deep",
            "pricing.deep",
            "model.deep",
            "quarter.body",
            "bad.body",
        ] {
            fs::copy(
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("examples/checkout")
                    .join(f),
                self.0.join(f),
            )
            .unwrap();
        }
        self.go("init . v0", "\"payable\":2520");
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn nominal_records_and_limits() {
    let t = Tmp::new();
    for (code, e) in [
        (
            "record A { x:I64 } record B { x:I64 } fn main()->A{return B(1);}",
            "E_TYPE",
        ),
        (
            "record A { x:I64,x:I64 } fn main()->Bool{return false;}",
            "E_SCHEMA",
        ),
        (
            "record A { b:B } list B(A,2); fn main()->I64{return 0;}",
            "E_SCHEMA",
        ),
        (
            "record A { x:I64 } fn main()->Bool{return A(1).oops;}",
            "E_FIELD",
        ),
        (
            "list X(I64,2); fn main()->X{return X.push(X.push(X.push(X.empty(),1),2),3);}",
            "E_BOUNDS",
        ),
        (
            "list X(I64,2); fn main()->I64{return X.empty()[-1];}",
            "E_BOUNDS",
        ),
        (
            "list X(I64,2); fn main()->I64{return X.empty()[0];}",
            "E_BOUNDS",
        ),
        (
            "list X(Bool,2); fn main()->X{return X.push(X.empty(),4);}",
            "E_TYPE",
        ),
        (
            "enum T {A,B} fn main()->I64{match T.A {T.A{return 1;}}}",
            "E_MATCH",
        ),
        (
            "enum T {A,B} fn main()->I64{match T.A {T.A{return 1;} T.A{return 2;}}}",
            "E_MATCH",
        ),
        (
            "enum T {A} fn main()->I64{match 1 {T.A{return 1;}}}",
            "E_TYPE",
        ),
        (
            "enum T {A,B} fn main()->I64{match T.B {T.A{return 1;} T.B{return 2;}}}",
            r#""value":2"#,
        ),
        (
            "fn Text()->I64{return 2;}fn main()->I64{return Text();}",
            r#""value":2"#,
        ),
        ("fn main()->Text{return \"abc\\z\";}", "E_TEXT"),
        (
            "fn main()->Text{return Text.slice(\"a中\",-1,1);}",
            "E_BOUNDS",
        ),
        (
            "fn main()->I64{return Text.parse_i64(\"9223372036854775808\");}",
            "E_NUMERIC",
        ),
    ] {
        t.put("probe.deep", &format!("module probe; {code}"));
        t.go("run probe.deep", e);
    }
}
#[test]
fn enum_data_utf8_and_lists_across_all_backends() {
    let t = Tmp::new();
    t.put(
        "shop.deep",
        r#"module shop;
    enum State{ New, Paid }
    record Sale{ memo:Text, cents:I64, state:State }
    list Sales(Sale,4);
    fn main()->Sales{
        let a=Sale(Text.slice("🐼中文",1,3),42,State.Paid);
        var b=Sales.push(Sales.empty(),a);
        for p in b { b=Sales.push(b,p); }
        assert b.len==2 && b[0]==b[1] && b[1].memo.len==2;
        return b;
    }"#,
    );
    for mode in ["verify", "vm", "native"] {
        t.go(&format!("--backend {mode} run shop.deep"),r#""value":[{"memo":"中文","cents":42,"state":"Paid"},{"memo":"中文","cents":42,"state":"Paid"}]"#);
    }
}
#[test]
fn project_gate_invocation_and_recovery() {
    let t = Tmp::new();
    t.cart();
    t.go("context . pricing.discount", r#""proof_required":true"#);
    t.go("patch . v0 bad pricing.discount bad.body", "E_UNPROVEN");
    t.go(
        "patch . v0 v1 pricing.discount quarter.body",
        r#""payable":2100"#,
    );
    t.go(
        "invoke . v0 app.quote text:陈|VIP|2800*1",
        r#""payable":2520"#,
    );
    t.go(
        "invoke . v1 app.quote text:陈|VIP|2800*1",
        r#""payable":2100"#,
    );
    t.go("rollback . v1 v2 v0 pricing.discount", r#""payable":2520"#);
    t.go("audit . v1", r#""evidence_match":true"#);
    let s = fs::read_to_string(t.0.join("model.deep"))
        .unwrap()
        .replace("Regular, Member", "Member, Regular");
    t.put("bad/model.deep", &s);
    t.go("commit . v2 bad2 bad/model.deep", "E_FROZEN");
}
#[test]
fn input_lines_are_never_commands() {
    let t = Tmp::new();
    t.cart();
    let mut child = Command::new(env!("CARGO_BIN_EXE_deep"))
        .args(["--compact", "stream", ".", "v0", "app.quote"])
        .current_dir(&t.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all("quit\n王|STD|80*3\npatch v0 v1 x y\n张|VIP|100*2\n".as_bytes())
        .unwrap();
    let out = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
    assert!(
        out.contains("\"rows\":4,\"rejected\":2")
            && out.contains("\"payable\":240")
            && out.contains("\"payable\":180"),
        "{out}"
    );
}
#[test]
fn pair_lookalike_cannot_cross_workspace_abi() {
    let t = Tmp::new();
    t.put("deep.ws", "package p\nroot p\n");
    t.put(
        "packages/p/app.deep",
        "module app; record Bill{first:I64,second:I64}fn main()->Bill{return Bill(2,3);}",
    );
    t.put(
        "packages/p/checks.deep",
        "module checks; fn test_ok()->Bool{return true;}",
    );
    t.go("ws init . v0", "E_GRAPH");
}
#[test]
fn patch_scanner_ignores_quoted_braces_and_comments() {
    let t = Tmp::new();
    t.put(
        "app.deep",
        r#"module app;fn main()->Text{return "θ } // \" fn a() {";}"#,
    );
    t.put(
        "checks.deep",
        "module checks;fn test_ok()->Bool{return true;}",
    );
    t.put("x.body", r#"{ return "}//{fn unrelated(){}"; }"#);
    t.go("init . v0", "θ");
    t.go("patch . v0 v1 app.main x.body", "unrelated");
    t.go("rollback . v1 v2 v0 app.main", "θ");
}
