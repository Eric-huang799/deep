//! The no-interference promises are machine-checked against the shipped
//! crates, the Cargo manifest and the source tree, not only documented.
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn the_binary_has_no_network_or_telemetry_dependency() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    // Only the assembler runtime is a dependency; it has no network code.
    let manifest = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let deps: Vec<&str> = manifest
        .lines()
        .skip_while(|line| line.trim() != "[dependencies]")
        .skip(1)
        .take_while(|line| !line.trim_start().starts_with('['))
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    assert_eq!(deps, ["dynasmrt = \"4\""], "unexpected dependency: {deps:?}");

    let allowed = [
        "bitflags",
        "byteorder",
        "deep",
        "dynasm",
        "dynasmrt",
        "fnv",
        "lazy_static",
        "libc",
        "memmap2",
        "proc-macro-error-attr2",
        "proc-macro-error2",
        "proc-macro2",
        "quote",
        "syn",
        "unicode-ident",
    ];
    let lock = fs::read_to_string(root.join("Cargo.lock")).unwrap();
    for line in lock.lines() {
        if let Some(name) = line.strip_prefix("name = \"") {
            let name = name.trim_end_matches('"');
            assert!(allowed.contains(&name), "unexpected locked crate {name}");
        }
    }
}

#[test]
fn the_source_tree_has_no_network_or_decision_services() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    sources(&root.join("src"), &mut files);
    // Lowercase so identifiers compare uniformly; these are no legitimate
    // part of a local, deterministic tool.
    let forbidden = [
        "std::net",
        "tcpsocket",
        "udpsocket",
        "unixstream",
        "tosocketaddrs",
        "socketaddr",
        "reqwest",
        "ureq::",
        "hyper::",
        "rustls",
        "native_tls",
        "openssl",
        "http://",
        "https://",
        "posthog",
        "mixpanel",
        "segment.io",
        "sentry",
        "amplitude",
        "dlopen",
        "loadlibrary",
        "libloading",
        "sh -c",
        "cmd /c",
    ];
    for file in files {
        let text = fs::read_to_string(&file).unwrap().to_lowercase();
        for word in forbidden {
            assert!(
                !text.contains(word),
                "{} contains forbidden capability marker {word}",
                file.display()
            );
        }
    }
}

#[test]
fn the_only_child_process_is_deep_itself() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    sources(&root.join("src"), &mut files);
    let mut callers = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).unwrap().to_lowercase();
        if text.contains("command::new") {
            callers.push(file.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    assert_eq!(
        callers,
        ["worker.rs"],
        "a new child-process call site needs a guarantees review"
    );
}

#[test]
fn guarantees_are_reported_as_machine_readable_json() {
    let out = Command::new(env!("CARGO_BIN_EXE_deep"))
        .arg("--compact")
        .arg("guarantees")
        .output()
        .unwrap();
    let raw = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{raw}");
    assert_eq!(raw.lines().count(), 1, "{raw}");
    for expected in [
        "\"ok\":true",
        "\"network\":false",
        "\"telemetry\":false",
        "\"remote_policy\":false",
        "\"content_refusal\":false",
        "\"deterministic\":true",
        "\"environment_controls\":false",
        "\"eval\":false",
        "\"plugins\":false",
        "\"ffi\":false",
        "\"shell\":false",
        "\"code_from_data\":false",
        "\"child_processes\":[\"self\"]",
        "\"evidence_marker\":1",
        "\"deep-w6\"",
    ] {
        assert!(raw.contains(expected), "missing {expected} in {raw}");
    }
    // The bare form has the same fields without the compact wrapper.
    let out = Command::new(env!("CARGO_BIN_EXE_deep"))
        .arg("guarantees")
        .output()
        .unwrap();
    let raw = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{raw}");
    assert!(raw.contains("\"network\":false"), "{raw}");
}
