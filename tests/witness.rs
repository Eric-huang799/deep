//! CLI witnesses must come from the failing frame, including after nested calls.
use std::{fs, path::PathBuf, process::Command};

struct Lab(PathBuf);
impl Lab {
    fn new(tag: &str, code: &str) -> Self {
        let tmp = std::env::var_os("DEEP_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        fs::create_dir_all(&tmp).unwrap();
        let dir = tmp
            .canonicalize()
            .unwrap()
            .join(format!("deep-witness-{}-{tag}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("trial.deep"), code).unwrap();
        Self(dir)
    }
    fn expect(&self, command: &[&str], id: &str, name: &str, args: &str, value: &str) {
        let mut baseline = None;
        for mode in ["vm", "native", "verify"] {
            let mut cli = Command::new(env!("CARGO_BIN_EXE_deep"));
            cli.current_dir(&self.0).args(["--backend", mode]);
            if mode == "verify" {
                cli.arg("--compact");
            }
            let out = cli.args(command).output().unwrap();
            let text = String::from_utf8(out.stdout).unwrap();
            assert_eq!(out.status.code(), Some(1), "{text}");
            assert_eq!(text.lines().count(), 1, "{text}");
            for field in [
                format!(r#""code":"{id}""#),
                format!(r#""context":"trial.{name}""#),
                r#""counterexample":{"#.to_owned(),
                format!(r#""function":"trial.{name}""#),
                format!(r#""args":{args}"#),
                format!(r#""result":{value}"#),
            ] {
                assert!(text.contains(&field), "{mode} missing {field} in {text}");
            }
            assert_eq!(baseline.get_or_insert(text.clone()), &text, "{mode}");
        }
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join("trial.deep"));
        let _ = fs::remove_dir(&self.0);
    }
}

#[test]
fn actual_callers_and_failed_postcondition() {
    let lab = Lab::new(
        "pair",
        r#"module trial;
        fn swap(n:I64,p:Pair,z:Bool)->Pair
            requires n > 0;
            ensures result == p;
        {
            let a=native.second(p);
            if z {return native.pair(a,native.first(p));}
            return p;
        }
        fn main()->Pair {
            let tmp = 19;
            return swap(tmp-2,native.pair(-9223372036854775808,9223372036854775807),true);
        }"#,
    );
    lab.expect(
        &["run", "trial.deep"],
        "E_ENSURES",
        "swap",
        r#"[17,{"first":-9223372036854775808,"second":9223372036854775807},true]"#,
        r#"{"first":9223372036854775807,"second":-9223372036854775808}"#,
    );
    lab.expect(
        &["call", "trial.deep", "swap", "-7", "-8,9", "false"],
        "E_REQUIRES",
        "swap",
        r#"[-7,{"first":-8,"second":9},false]"#,
        "null",
    );
}

#[test]
fn assertion_in_recursive_leaf_and_vector_result() {
    let lab = Lab::new(
        "leaf",
        r#"module trial;
        fn descend(x:I64)->Bool {
            if x > 0 {return descend(x - 1);}
            assert x > 0;
            return true;
        }
        fn vector()->F32x4 ensures false; { return native.f32x4(-5,7,2,0); }
    "#,
    );
    lab.expect(
        &["call", "trial.deep", "descend", "5"],
        "E_ASSERT",
        "descend",
        "[0]",
        "null",
    );
    lab.expect(
        &["call", "trial.deep", "vector"],
        "E_ENSURES",
        "vector",
        "[]",
        "[-5.0, 7.0, 2.0, 0.0]",
    );
}
