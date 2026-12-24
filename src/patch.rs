//! Locate byte ranges without parsing or reprinting a validated release.
//! The worker still parses, type checks and executes the entire candidate.
use crate::{fault, Res, MAX_FILE};
use std::ops::Range;

fn invalid() -> String {
    fault(
        "E_PATCH",
        "expected one {...} body or a full fn definition of the target function",
    )
}

// Only identifiers and braces are significant here. Deep has line comments
// and escaped string literals. Skip strings as one token, even when they contain braces.
fn tokens(mut text: &str) -> impl Iterator<Item = (usize, &str)> {
    let len = text.len();
    std::iter::from_fn(move || loop {
        text = text.trim_start_matches([' ', '\t', '\r', '\n']);
        if text.starts_with("//") {
            text = &text[text.find(['\r', '\n'])?..];
            continue;
        }
        let offset = len - text.len();
        let first = text.chars().next()?;
        if first == '"' {
            let mut escaped = false;
            let mut size = text.len();
            for (i, b) in text.bytes().enumerate().skip(1) {
                if escaped {
                    escaped = false;
                    continue;
                }
                if b == b'\\' {
                    escaped = true;
                }
                if b == b'"' {
                    size = i + 1;
                    break;
                }
            }
            let (token, rest) = text.split_at(size);
            text = rest;
            return Some((offset, token));
        }
        let mut width = text
            .bytes()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == b'_')
            .count();
        if width == 0 {
            width = first.len_utf8();
        }
        let (token, rest) = text.split_at(width);
        text = rest;
        return Some((offset, token));
    })
}

// The caller consumed the opening brace. Match the outer closing brace
// iteratively, including for deeply nested, not-yet-validated patch files.
fn block_end<'a>(tokens: &mut impl Iterator<Item = (usize, &'a str)>) -> Res<usize> {
    let mut depth = 1;
    for (i, token) in tokens {
        match token {
            "{" => depth += 1,
            "}" if depth == 1 => return Ok(i + 1),
            "}" => depth -= 1,
            _ => {}
        }
    }
    Err(invalid())
}

pub(crate) fn names(src: &str) -> Vec<String> {
    let mut stream = tokens(src);
    let mut out = Vec::new();
    while let Some((_, token)) = stream.next() {
        if token == "fn" {
            if let Some((_, name)) = stream.next() {
                out.push(name.to_owned())
            }
        }
    }
    out.sort();
    out
}
pub(crate) fn declaration(src: &str, function: &str) -> Res<(usize, Range<usize>)> {
    let mut stream = tokens(src);
    let mut found = None;
    while let Some((decl, token)) = stream.next() {
        if token != "fn" {
            continue;
        }
        let (_, name) = stream.next().ok_or_else(invalid)?;
        let Some((start, "{")) = stream.find(|(_, t)| matches!(*t, "{" | "}" | "fn")) else {
            return Err(invalid());
        };
        let end = block_end(&mut stream)?;
        if name == function {
            if found.is_some() {
                return Err(fault("E_PATCH", "ambiguous function name"));
            }
            found = Some((decl, start..end));
        }
    }
    found.ok_or_else(|| fault("E_PATCH", "function absent in release"))
}

fn span(src: &str, function: &str) -> Res<Range<usize>> {
    Ok(declaration(src, function)?.1)
}
pub(crate) fn unchanged(old: &str, new: &str, f: &str) -> Res<()> {
    let (a, ra) = declaration(old, f)?;
    if let Ok((b, rb)) = declaration(new, f) {
        if old[a..ra.end] == new[b..rb.end] {
            return Ok(());
        }
    }
    Err(crate::store::conflict())
}

pub(crate) fn read_body<'a>(src: &'a str, function: &str) -> Res<&'a str> {
    Ok(&src[span(src, function)?])
}

// A full function definition is accepted when everything before the body
// brace has the same tokens as the released declaration. Comments and
// whitespace may differ; signatures, parameter names and contracts may not.
fn whole_function<'a>(src: &str, function: &str, text: &'a str) -> Res<&'a str> {
    let mut first = tokens(text);
    if !matches!(first.next(), Some((_, "fn"))) {
        return Ok(text);
    }
    let (start, range) = declaration(text, function)?;
    if tokens(&text[..start]).next().is_some() || range.end != text.len() {
        return Err(invalid());
    }
    let (old, old_range) = declaration(src, function)?;
    let header = |s: &str| {
        tokens(s)
            .map(|(_, token)| token.to_owned())
            .collect::<Vec<_>>()
    };
    if header(&text[start..range.start]) != header(&src[old..old_range.start]) {
        return Err(fault(
            "E_PATCH",
            "the released signature and contracts are frozen; only the body may change",
        ));
    }
    Ok(&text[range])
}

pub(crate) fn replace(src: &str, function: &str, body: &str) -> Res<String> {
    if src.len() > MAX_FILE || body.len() > MAX_FILE {
        return Err(fault("E_LIMIT", "module or patch exceeds 256 KiB"));
    }
    let range = span(src, function)?;
    let body = body
        .strip_prefix('\u{feff}')
        .unwrap_or(body)
        .trim_matches([' ', '\t', '\r', '\n']);
    let body = whole_function(src, function, body)?;
    let mut stream = tokens(body);
    if stream.next() != Some((0, "{")) || block_end(&mut stream)? != body.len() {
        return Err(invalid());
    }
    let size = src.len() - range.len() + body.len();
    if size > MAX_FILE {
        return Err(fault("E_LIMIT", "patched module exceeds 256 KiB"));
    }
    let mut result = String::with_capacity(size);
    result.push_str(&src[..range.start]);
    result.push_str(body);
    result.push_str(&src[range.end..]);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_named_body_changes() {
        let before = "\u{feff}module m; // fn f() -> I64 {伪}\r\n\
                      fn f1()->I64{return 1;}\rfn // 注释 }\n f(\r\nx:I64) -> I64 \n\
                      requires x > 0; // {\n ensures result > 0;\t";
        let old = "{ if x == 2 { return 1; } // }\r\nreturn x; }";
        let after = "fn _f()->I64{return f1();} // fn f() {}";
        let src = format!("{before}{old}{after}");
        assert_eq!(read_body(&src, "f").unwrap(), old);
        assert_eq!(read_body(&src, "_f").unwrap(), "{return f1();}");
        assert_eq!(replace(&src, "f", old).unwrap(), src);
        let new = "{ // } fn other() { 中文\rwhile false { } return x / 2; }";
        assert_eq!(
            replace(&src, "f", &format!("\u{feff} \r\n{new}\t\n")).unwrap(),
            format!("{before}{new}{after}")
        );
        for missing in ["F", "m.f", "", "f2"] {
            assert!(read_body(&src, missing).unwrap_err().contains("E_PATCH"));
        }
    }

    #[test]
    fn fragments_cannot_cross_body_boundaries() {
        let src = "module m; fn f()->I64{return 1;}fn g()->I64{return 2;}";
        // Legal boundary. The worker diagnoses the missing return.
        assert!(replace(src, "f", "{}").is_ok());
        for s in [
            "",
            "return 3;",
            "{",
            "{ // }",
            "{}{}",
            "{if true { }",
            "{return 1;} // suppress g",
            "// heading\n{}",
            "{return 3;}fn g()->I64{return 4;}",
            "{return 3;\r// }\n} ;",
        ] {
            assert!(replace(src, "f", s).unwrap_err().contains("E_PATCH"), "{s}");
        }
        assert!(read_body("module m; fn f(){} fn f(){}", "f").is_err());
        assert!(read_body("module m; fn f(){//}", "f").is_err());
        let big = format!("{{{}}}", " ".repeat(MAX_FILE - 2));
        assert!(replace(src, "f", &big).unwrap_err().contains("E_LIMIT"));
    }

    #[test]
    fn full_function_definitions_are_accepted_with_a_matching_header() {
        let src = "module m;\nfn f(x: I64) -> I64 requires x > 0; ensures result >= 0; { return x; }";
        // A full definition replaces only its body; comments and spacing in
        // the header may differ, the tokens may not.
        let full = "// comment\nfn f( x:I64 ) -> I64\n  requires x > 0;\n  ensures result >= 0; { return x + 1; }";
        let replaced = replace(src, "f", full).unwrap();
        assert_eq!(
            replaced,
            "module m;\nfn f(x: I64) -> I64 requires x > 0; ensures result >= 0; { return x + 1; }"
        );
        // Replacing the resulting body with itself is idempotent.
        assert_eq!(replace(&replaced, "f", full).unwrap(), replaced);
        for bad in [
            "fn f(x: I64) -> I64 { return x; }",
            "fn f(x: I64) -> Bool requires x > 0; ensures result >= 0; { return true; }",
            "fn f(y: I64) -> I64 requires y > 0; ensures result >= 0; { return y; }",
            "fn g(x: I64) -> I64 requires x > 0; ensures result >= 0; { return x; }",
            "fn f(x: I64) -> I64 requires x >= 0; ensures result >= 0; { return x; }",
            "fn f(x: I64) -> I64 requires x > 0; ensures result >= 0; { return x; } fn g() -> I64 { return 1; }",
            "fn f(x: I64) -> I64 requires x > 0; ensures result >= 0;",
            "return x;",
        ] {
            assert!(replace(src, "f", bad).unwrap_err().contains("E_PATCH"), "{bad}");
        }
    }
}
