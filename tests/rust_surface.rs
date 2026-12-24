//! Rust-like surface: `mod`, `pub`, `struct`, lowercase types, `let mut`,
//! brace constructors and nested block comments all lower to the same core.
use std::{
    fs,
    path::PathBuf,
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
            "deep-surface-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn rust_surface() -> Self {
        let f = Self::new();
        f.write(
            "deep.ws",
            "record Item@1 sku:Text count:I64\n\
             package src\npackage root src\n\
             output src item:Item@1\nroot root\n",
        );
        f.write(
            "packages/src/app.deep",
            "mod app;\n\
             /* a Rust-style comment /* that nests */\n                over several lines */\n\
             pub struct Item { sku: String, count: i64 }\n\
             pub fn item() -> Item { return Item { count: 4, sku: \"bolt\" }; }\n\
             pub fn sum() -> i64 {\n\
                 let mut total = Item { sku: \"a\", count: 2 }.count;\n\
                 total = total + 3;\n\
                 return total;\n\
             }\n\
             pub fn main() -> i64 { return 2; }\n",
        );
        f.write(
            "packages/src/checks.deep",
            "mod checks;\n\
             pub fn test_fields() -> bool {\n\
                 let x = app.item();\n\
                 let again = Item { count: 7, sku: \"b\" };\n\
                 return x.count == 4 && x.sku == \"bolt\" && again.sku == \"b\";\n\
             }\n",
        );
        f.write(
            "packages/root/app.deep",
            "mod app;\n\
             fn main() -> i64 { return deps.src__item().count; }\n",
        );
        f.write(
            "packages/root/checks.deep",
            "mod checks;\n\
             fn test_dep() -> bool { return deps.src__item().sku == \"bolt\"; }\n",
        );
        f
    }
    fn write(&self, path: &str, text: &str) {
        let p = self.0.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }
    fn output(&self, args: &[&str]) -> (bool, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_deep"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        (out.status.success(), String::from_utf8(out.stdout).unwrap())
    }
    fn ok(&self, args: &[&str], tokens: &[&str]) -> String {
        let (success, raw) = self.output(args);
        assert!(success, "{args:?} {raw}");
        assert!(raw.contains("\"ok\":true"), "{args:?} {raw}");
        for expected in tokens {
            assert!(raw.contains(expected), "{args:?} missing {expected} in {raw}");
        }
        raw
    }
    fn no(&self, args: &[&str], code: &str) {
        let (success, raw) = self.output(args);
        assert!(!success, "{args:?} unexpectedly succeeded: {raw}");
        assert!(raw.contains(&format!("\"code\":\"{code}\"")), "{args:?} {raw}");
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn rust_style_workspace_runs_and_verifies() {
    let f = Fixture::rust_surface();
    f.ok(
        &["--compact", "ws", "init", ".", "v0"],
        &[
            r#""value":4"#,
            r#""item":{"sku":"bolt","count":4}"#,
            r#""verified":2"#,
            r#""tests":2"#,
        ],
    );
    // let mut binds a mutable local; brace fields were reordered at compile time.
    f.ok(
        &["--compact", "ws", "invoke", ".", "v0", "src.app.sum"],
        &[r#""value":5"#],
    );
    // Module constructors still work without changing the frozen port.
    f.ok(&["--compact", "ws", "run", ".", "v0"], &[r#""value":4"#]);
}

#[test]
fn brace_constructors_report_missing_unknown_and_duplicate_fields() {
    let f = Fixture::new();
    let cases = [
        ("missing", "let p = P { a: 1 };"),
        ("unknown", "let p = P { a: 1, b: true, c: 1 };"),
        ("duplicate", "let p = P { a: 1, a: 2, b: true };"),
    ];
    for (name, binding) in cases {
        f.write(
            &format!("{name}.deep"),
            &format!(
                "mod {name};\nstruct P {{ a: i64, b: bool }}\n\
                 fn main() -> i64 {{ {binding} return 0; }}\n"
            ),
        );
        f.no(&["--compact", "run", &format!("{name}.deep")], "E_TYPE");
        let (_, raw) = f.output(&["--compact", "run", &format!("{name}.deep")]);
        assert!(raw.contains("\"hint\":"), "{name}: {raw}");
        if name == "duplicate" {
            assert!(raw.contains("only once"), "{name}: {raw}");
        } else {
            assert!(raw.contains("available fields: a, b"), "{name}: {raw}");
        }
    }
    // Field order in the constructor is free.
    f.write(
        "ordered.deep",
        "mod ordered;\nstruct P { a: i64, b: bool }\n\
         fn main() -> i64 { let p = P { b: true, a: 7 }; if p.b { return p.a; } return 0; }\n",
    );
    f.ok(&["--compact", "run", "ordered.deep"], &[r#""value":7"#]);
    // The original keyword/type/constructor spelling keeps working.
    f.write(
        "legacy.deep",
        "module legacy;\nrecord P { a: I64 }\nfn main() -> I64 { let p = P(3); return p.a; }\n",
    );
    f.ok(&["--compact", "run", "legacy.deep"], &[r#""value":3"#]);
}

#[test]
fn let_mut_is_mutable_and_plain_let_is_not() {
    let f = Fixture::new();
    f.write(
        "mut.deep",
        "mod mut;\nfn main() -> i64 { let mut n = 1; n = n + 2; return n; }\n",
    );
    f.ok(&["--compact", "run", "mut.deep"], &[r#""value":3"#]);
    f.write(
        "immutable.deep",
        "mod immutable;\nfn main() -> i64 { let n = 1; n = 2; return n; }\n",
    );
    f.no(&["--compact", "run", "immutable.deep"], "E_IMMUTABLE");
    let (_, raw) = f.output(&["--compact", "run", "immutable.deep"]);
    assert!(raw.contains("let mut"), "{raw}");
    // A `?` outside Option/Result gets the compatible-return-type hint.
    f.write(
        "question.deep",
        "mod question;\nfn f(x: i64) -> i64 { let y = x?; return y; }\n\
         fn main() -> i64 { return f(1); }\n",
    );
    f.no(&["--compact", "run", "question.deep"], "E_TYPE");
    let (_, raw) = f.output(&["--compact", "run", "question.deep"]);
    assert!(raw.contains("Option or Result"), "{raw}");
    // Unclosed and unopened block comments are still diagnostics.
    f.write("open.deep", "mod open;\n/* never closed\nfn main() -> i64 { return 1; }\n");
    f.no(&["--compact", "run", "open.deep"], "E1002");
    f.write("stray.deep", "mod stray;\n*/ fn main() -> i64 { return 1; }\n");
    f.no(&["--compact", "run", "stray.deep"], "E1002");
}

#[test]
fn a_final_expression_is_the_function_value() {
    let f = Fixture::new();
    f.write(
        "tail.deep",
        "mod tail;\nfn add(a: i64, b: i64) -> i64 { a + b }\n\
         fn twice(x: i64) -> i64 { let y = add(x, x); y }\n\
         fn main() -> i64 { twice(3) }\n",
    );
    f.ok(
        &["--compact", "run", "tail.deep"],
        &[r#""value":6"#],
    );
    // A semicolon turns the final value into an unused expression statement,
    // which Deep does not support; the parser must say so rather than guess.
    f.write(
        "semi.deep",
        "mod semi;\nfn main() -> i64 { 1 + 2; }\n",
    );
    let (success, raw) = f.output(&["--compact", "run", "semi.deep"]);
    assert!(!success, "{raw}");
    assert!(raw.contains("\"code\":\"E1002\""), "{raw}");
    // Nested blocks stay statement-only; a bare value there is still an error.
    f.write(
        "branch.deep",
        "mod branch;\nfn f(x: i64) -> i64 { if x > 0 { 1 } else { 0 } }\n\
         fn main() -> i64 { return f(1); }\n",
    );
    let (success, _) = f.output(&["--compact", "run", "branch.deep"]);
    assert!(!success);
}
