//! Exercise both actual backends and the version policy through the public CLI.
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Lab(PathBuf);
impl Lab {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::var_os("DEEP_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = root.join(format!(
            "data070-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn put(&self, file: &str, source: &str) {
        let file = self.0.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, source).unwrap();
    }
    fn go(&self, cmd: &str, expected: &str) {
        let output = Command::new(env!("CARGO_BIN_EXE_deep"))
            .args(cmd.split_ascii_whitespace())
            .current_dir(&self.0)
            .output()
            .unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            output.status.success(),
            !expected.starts_with("E_"),
            "{cmd}: {text}"
        );
        assert_eq!(text.lines().count(), 1, "{cmd}: {text}");
        assert!(
            text.contains(expected),
            "{cmd}: expected {expected}, got {text}"
        );
    }
    fn run(&self, code: &str, expected: &str) {
        self.put("a.deep", &format!("module a; {code}"));
        self.go("run a.deep", expected);
    }
    fn backends(&self, cmd: &str, expected: &str) {
        for mode in ["vm", "native", "verify"] {
            self.go(&format!("--compact --backend {mode} {cmd}"), expected);
        }
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn inventory_keeps_validation_errors_in_the_result_type() {
    let lab = Lab::new();
    lab.put("data070.deep", include_str!("../examples/data070.deep"));
    lab.backends("run data070.deep", r#""value":{"ok":{"key":"上海","value":[{"key":"BOLT","value":10},{"key":"WIDGET","value":10}]}}"#);
    lab.backends(
        "call data070.deep ingest text:上海|bolt:1|bolt:bad",
        r#""value":{"err":{"key":"invalid quantity","value":2}}"#,
    );
    lab.backends(
        "call data070.deep total text:上海|bolt:3|BOLT:12|xyz:72",
        r#""value":87"#,
    );
}

#[test]
fn map_lookup_equality_and_iteration_are_canonical() {
    let lab = Lab::new();
    lab.put(
        "a.deep",
        r#"module a;
        type Book = Map<Text, I64, 2>;
        type Maybe = Option<I64>;
        type One = List<I64,1>;
        fn main()->Book {
            let a=Book.put(Book.empty(),"山",1);
            let b=Book.put(a,"A",2);
            let c=Book.put(Book.put(Book.empty(),"A",2),"山",1);
            assert b==c && b.len==2 && a.len==1;
            assert Book.contains(b,"A") && b["山"]==1;
            assert Book.key_at(c,0)=="A" && Book.value_at(c,1)==1;
            assert Maybe.lookup(a,"山")==Maybe.some(1) && Maybe.lookup(a,"A").is_none;
            assert Maybe.lookup(One.push(One.empty(),12),0).value==12;
            assert Maybe.lookup(One.empty(),-1)==Maybe.none();
            assert Book.remove(b,"A")==a && Book.remove(a,"not-there")==a;
            var names="";
            var next=b;
            for key in next {
                names=Text.concat(names,key);
                next=Book.remove(next,key);
            }
            assert names=="A山" && next.len==0;
            return Book.put(b,"A",3);
        }"#,
    );
    lab.backends(
        "run a.deep",
        r#""value":[{"key":"A","value":3},{"key":"山","value":1}]"#,
    );
    lab.run(
        r#"type X=Map<I64,Bool,2>; fn main()->I64{
        let a=X.put(X.put(X.empty(),100,true),-4,false);
        var n=0;for k in a {n=n+k;} return n;}"#,
        r#""value":96"#,
    );
    lab.run(
        r#"type X=Map<Pair,Text,3>; fn main()->Text{
        let m=X.put(X.empty(),native.pair(1,-1),"ok");
        return m[native.pair(1,-1)];}"#,
        r#""value":"ok""#,
    );
}

#[test]
fn propagate_only_real_variants_and_check_the_return_contract() {
    let lab = Lab::new();
    lab.put(
        "a.deep",
        r#"module a;
        type Num=Result<I64,Text>;
        type Word=Result<Text,Text>;
        type Empty=Option<I64>;
        type Flag=Option<Bool>;
        fn format(s:Text)->Word{
            let n=Num.parse_i64(s)?;
            return Word.ok(Text.from_i64(n+7));
        }
        fn flag(s:Text)->Flag{
            var v=Empty.parse_i64(s)?;
            v=v+1;return Flag.some(v>0);
        }
        fn gated(s:Text)->Word ensures result.is_ok;{
            let n=Num.parse_i64(s)?;
            return Word.ok(Text.from_i64(n));
        }
        fn main()->Bool{
            assert Num.unwrap_or(Num.err("e"),14)==14;
            assert flag("-1")==Flag.some(false) && flag("bad")==Flag.none();
            assert format("bad")==Word.err("invalid I64");
            return format("42").value=="49";
        }"#,
    );
    lab.backends("run a.deep", r#""value":true"#);
    lab.backends(
        "call a.deep format text:9223372036854775808",
        r#""value":{"err":"invalid I64"}"#,
    );
    lab.backends("call a.deep flag text:bad", r#""value":{"none":true}"#);
    lab.backends("call a.deep gated text:bad", "E_ENSURES");
    for src in [
        "record R{value:I64,is_none:Bool}type X=Option<I64>;fn main()->X{let v=R(0,true)?;return X.some(v);}",
        "type X=Option<I64>;fn main()->I64{let v=X.none()?;return v;}",
        "type X=Option<I64>;type Y=Result<I64,Text>;fn main()->Y{let v=X.some(2)?;return Y.ok(v);}",
        "type X=Result<I64,Bool>;type Y=Result<I64,Text>;fn main()->Y{let v=X.ok(2)?;return Y.ok(v);}",
        "type X=List<Text,2>;type Y=Option<I64>;fn main()->Y{return Y.lookup(X.empty(),0);}",
    ] {lab.run(src,"E_TYPE");}
}
#[test]
fn matches_are_total_and_payload_is_scoped() {
    let lab = Lab::new();
    for (src, expected) in [
        ("type O=Option<I64>;fn main()->I64{match O.some(7){O.some(x){return x;}}}", "E_MATCH"),
        ("type R=Result<I64,Text>;fn main()->I64{match R.ok(7){R.ok(x){return x;}R.ok(y){return y;}}}", "E_MATCH"),
        ("type O=Option<I64>;fn main()->I64{match O.some(7){O.some(x){return x;}O.none{return x;}}}", "E_UNKNOWN_NAME"),
        ("type O=Option<I64>;type Q=Option<I64>;fn main()->I64{match O.none(){Q.none{return 0;}Q.some(x){return x;}}}", "E_TYPE"),
        ("type O=Option<I64>;fn main()->I64{return O.none().value;}", "E_UNWRAP"),
        ("type R=Result<I64,Text>;fn main()->Text{return R.ok(3).error;}", "E_UNWRAP"),
        ("type R=Result<I64,I64>;fn main()->Bool{return R.ok(0)!=R.err(0);}", r#""value":true"#),
    ] {lab.run(src,expected);}
}

#[test]
fn library_handles_unicode_empty_pieces_and_limits() {
    let lab = Lab::new();
    lab.put(
        "a.deep",
        r#"module a;
        type Words=List<Text,4>; type N=List<I64,3>;
        fn main()->Text{
            let a=Words.split(" 🐼||乙|","|");
            assert a.len==4 && a[3]=="" && Words.contains(a,"乙");
            let b=Words.remove(Words.reverse(a),0);
            let s=Text.trim(Words.join(b,":"));
            assert Text.ends_with(s,"🐼") && Text.lower_ascii(Text.upper_ascii("A乙"))=="a乙";
            let x=N.push(N.empty(),7);
            assert N.sum(N.concat(x,N.push(x,3)))==17;
            return Text.replace(s,"::",":");
        }"#,
    );
    lab.backends("run a.deep", r#""value":"乙: 🐼""#);
    for (src,expected) in [
        ("type X=Map<I64,Bool,1>;fn main()->X{return X.put(X.put(X.empty(),0,true),1,true);}", "E_BOUNDS"),
        ("type X=Map<I64,Bool,1>;fn main()->Bool{return X.empty()[1];}", "E_KEY"),
        ("type X=Map<I64,Bool,1>;fn main()->I64{return X.key_at(X.empty(),0);}", "E_BOUNDS"),
        ("type X=List<Text,2>;fn main()->X{return X.split(\"a,,b\",\",\");}", "E_BOUNDS"),
        ("type X=List<Text,2>;fn main()->X{return X.split(\"a\",\"\");}", "E_TEXT"),
        ("type X=List<I64,2>;fn main()->I64{return X.sum(X.push(X.push(X.empty(),9223372036854775807),1));}","E_OVERFLOW"),
    ] {lab.run(src,expected);}
    lab.run(
        &format!(
            r#"fn main()->Text{{return Text.replace("{}","x","xx");}}"#,
            "x".repeat(3000)
        ),
        "E_LIMIT",
    );
}

#[test]
fn generic_templates_reject_invalid_schemas_and_preserve_nominal_identity() {
    let lab = Lab::new();
    for schema in [
        "record Box<T>{v:T} type Bad=Box<Bool,I64>;",
        "record Box<T>{v:T} type Bad=Box<Unknown>;",
        "record Box<T>{v:T} type Bad=Box<Bad>;",
        "record Box<T>{v:T} type Bad=Box<Other>; type Other=Option<Bad>;",
        "record Box<T>{v:T,v:Text}",
        "record Box<T,T>{v:T}",
        "record Missing<T>{v:T,x:Unknown}",
        "type Broken=NoSuchTemplate<I64>;",
        "type Broken=Map<Broken,I64,3>;",
    ] {
        lab.run(&format!("{schema}fn main()->I64{{return 1;}}"), "E_SCHEMA");
    }
    lab.run(
        "record Box<T>{v:T} type A=Box<I64>;type B=Box<I64>;fn main()->A{return B(2);}",
        "E_TYPE",
    );
    lab.run(
        "type A=Wrap<I64>;record Wrap<T>{v:T} fn main()->I64{return A(2).v;}",
        r#""value":2"#,
    );
}

#[test]
fn baseline_freezes_templates_even_if_expansion_is_identical() {
    let lab = Lab::new();
    lab.put(
        "types.deep",
        "module types; record Entry<K,V>{key:K,value:V} fn marker()->I64{return 0;}",
    );
    lab.put(
        "app.deep",
        "module app; type Row=Entry<Text,I64>;fn main()->Row{return Row(\"a\",2);}",
    );
    lab.put(
        "checks.deep",
        "module checks;fn test_ok()->Bool{return app.main().value>0;}",
    );
    lab.go("init . v0", r#""value":{"key":"a","value":2}"#);
    lab.go("context . app.main", "Entry<Text, I64>");
    lab.put(
        "candidate/types.deep",
        "module types;record Entry<K,W>{key:K,value:W} fn marker()->I64{return 0;}",
    );
    lab.go("commit . v0 invalid candidate/types.deep", "E_FROZEN");
    lab.put("edit.body", r#"{return Row("b",4);}"#);
    lab.go(
        "patch . v0 v1 app.main edit.body",
        r#""value":{"key":"b","value":4}"#,
    );
    lab.go(
        "rollback . v1 v2 v0 app.main",
        r#""value":{"key":"a","value":2}"#,
    );
    lab.go("audit . v1", r#""evidence_match":true"#);
}
