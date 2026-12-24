//! Check that the public CLI preserves both I64 components, including in compact mode.
use std::process::Command;

fn call(args: &[&str], success: bool) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_deep"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(args)
        .output()
        .unwrap();
    let reply = String::from_utf8(result.stdout).unwrap();
    assert_eq!(result.status.success(), success, "{reply:?}");
    assert_eq!(reply.lines().count(), 1, "{reply:?}");
    reply
}

#[test]
fn pair_in_all_backends() {
    let file = "examples/pair.deep";
    for mode in ["vm", "native", "verify"] {
        let reply = call(&["--backend", mode, "--compact", "run", file], true);
        assert!(
            reply.contains(r#""value":{"first":11,"second":15}"#),
            "{reply}"
        );
        let reply = call(
            &[
                "--backend",
                mode,
                "call",
                file,
                "valid",
                "9223372036854775807,-1",
            ],
            true,
        );
        assert!(reply.contains(r#""value":false"#), "{reply}");
    }
}

#[test]
fn malformed_pair_arguments() {
    for invalid in ["1,", ",2", "1,2,3", "9223372036854775808,0", "true,3"] {
        let reply = call(&["call", "examples/pair.deep", "valid", invalid], false);
        assert!(reply.contains(r#""code":"E_ARGUMENT""#), "{reply}");
    }
}
