//! Every public diagnostic literal needs a row in the language reference.
use std::{collections::BTreeSet, fs, path::Path};

const REFERENCE: &str = include_str!("../LANGUAGE.md");

fn is_code(text: &str) -> bool {
    matches!(text, "E1001" | "E1002" | "E1003" | "E1004")
        || text.strip_prefix("E_").is_some_and(|s| {
            s.starts_with(|c: char| c.is_ascii_uppercase())
                && s.bytes()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
        })
}

// Inspect exact quoted literals, never symbols such as ECDSA_P256 or fragments
// from prose. The runtime modules keep their unit tests in a trailing block.
fn collect(path: &Path, codes: &mut BTreeSet<String>) {
    for entry in fs::read_dir(path).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let ty = entry.file_type().unwrap();
        if ty.is_dir() {
            collect(&path, codes);
        } else if ty.is_file() && path.extension().is_some_and(|e| e == "rs") {
            let src = fs::read_to_string(&path).unwrap();
            for line in src.lines().take_while(|s| s.trim() != "#[cfg(test)]") {
                let code = line.split_once("//").map_or(line, |(text, _)| text);
                for literal in code.split('"').skip(1).step_by(2) {
                    if is_code(literal) {
                        codes.insert(literal.to_owned());
                    }
                }
            }
        }
    }
}

#[test]
fn all_diagnostics_are_documented() {
    let mut emitted = BTreeSet::new();
    collect(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut emitted,
    );
    for known in ["E_IO", "E1002", "E_NOT_REVOKED"] {
        assert!(emitted.contains(known), "source scan missed {known}");
    }
    let documented: BTreeSet<_> = REFERENCE
        .lines()
        .filter_map(|line| {
            line.strip_prefix('|')?
                .split_once('|')
                .map(|(head, _)| head)
        })
        .flat_map(|head| head.split('`').skip(1).step_by(2))
        .filter(|s| is_code(s))
        .map(str::to_owned)
        .collect();
    let missing: Vec<_> = emitted.difference(&documented).collect();
    assert!(
        missing.is_empty(),
        "Add diagnostic rows to LANGUAGE.md for {missing:?}"
    );
    let obsolete: Vec<_> = documented.difference(&emitted).collect();
    assert!(
        obsolete.is_empty(),
        "Review obsolete diagnostic rows in LANGUAGE.md for {obsolete:?}"
    );
}
