//! Per-function static obligations are distinct from the overall program verdict.
//! Only a directive in frozen checks can make a static result a release condition.
use crate::{bytecode::Code, model::*, proof, quoted, Sources};
use std::collections::{BTreeMap as Map, BTreeSet};

type Program<'a> = Map<String, &'a Code>;
pub fn gates(checks: &str) -> DResult<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for (i, line) in checks
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .split(['\r', '\n'])
        .enumerate()
    {
        let Some(d) = line.trim_start().strip_prefix("//") else {
            continue;
        };
        let d = d.trim_start();
        if !d.starts_with("deep:prove") {
            continue;
        }
        let err = || {
            Error::new(
                "E_POLICY",
                Pos {
                    line: i + 1,
                    col: 1,
                },
                "expected // deep:prove module.function, at most 16 distinct gates",
            )
            .at("checks")
        };
        let mut tokens = d.split_whitespace();
        if tokens.next() != Some("deep:prove") {
            return Err(err());
        }
        let name = tokens.next().ok_or_else(err)?;
        if !name.contains('.')
            || tokens.next().is_some()
            || out.len() >= 16
            || !out.insert(name.to_owned())
        {
            return Err(err());
        }
    }
    Ok(out)
}
// Do not run a path checker for code with no postcondition or assertion.
fn has_assertion(body: &[Stmt]) -> bool {
    body.iter().any(|s| match &s.kind {
        StmtKind::Assert(_) => true,
        StmtKind::If(_, yes, no) => has_assertion(yes) || has_assertion(no),
        StmtKind::While(_, sub) => has_assertion(sub),
        _ => false,
    })
}

// A direct call in the straight-line prefix passes an unrestricted integer
// to a formal with a necessary, non-tautological bound. This cheap rejection
// shortcut is only for the optional summary. It cannot certify any code.
// A gate or an explicit query still checks the actual implementation and can
// produce an independently executed counterexample.
fn narrows(expr: &Expr, formal: &str) -> bool {
    let ExprKind::Binary(op, lhs, rhs) = &expr.kind else {
        return false;
    };
    if op == "&&" {
        return narrows(lhs, formal) || narrows(rhs, formal);
    }
    match (&lhs.kind, &rhs.kind) {
        (ExprKind::Var(n), ExprKind::Lit(Value::I64(k))) if n == formal => match op.as_str() {
            ">=" => *k != i64::MIN,
            "<=" => *k != i64::MAX,
            "<" | ">" | "==" | "!=" => true,
            _ => false,
        },
        _ => false,
    }
}

fn narrowing_call(f: &Function, defs: &Map<&str, &Function>) -> Option<Pos> {
    if !f.requires.is_empty() || f.params.is_empty() || f.ensures.is_empty() {
        return None;
    }
    for stmt in &f.body {
        let expr = match &stmt.kind {
            StmtKind::Let(_, _, e) | StmtKind::Assign(_, e) | StmtKind::Return(e) => e,
            _ => break,
        };
        if let ExprKind::Call(target, args) = &expr.kind {
            for (i, arg) in args.iter().enumerate() {
                let ExprKind::Var(n) = &arg.kind else {
                    continue;
                };
                if !f.params.iter().any(|(name, t)| name == n && *t == Ty::I64) {
                    continue;
                }
                let Some(callee) = defs.get(target.as_str()) else {
                    continue;
                };
                if let Some((formal, Ty::I64)) = callee.params.get(i) {
                    if callee.requires.iter().any(|e| narrows(e, formal)) {
                        return Some(expr.pos);
                    }
                }
            }
        }
        if matches!(stmt.kind, StmtKind::Return(_)) {
            break;
        }
    }
    None
}

// Only reuse the immutable summary of a call-free function in this compiler
// instance. Callers may become unprovable after any implementation edit even
// if their signatures are unchanged. Mandatory gates always run from scratch.
pub type Brief = (&'static str, String);
pub fn verify<'a>(
    program: &Program<'_>,
    functions: impl Iterator<Item = (&'a String, &'a Function, &'a std::cell::OnceCell<Brief>)> + Clone,
    gates: &BTreeSet<String>,
) -> DResult<(String, String, usize)> {
    for gate in gates {
        if !program.contains_key(gate) {
            return Err(
                Error::new("E_UNPROVEN", Pos::default(), "required function missing").at(gate),
            );
        }
    }
    let mut entries = vec![];
    let mut proved = 0;
    let mut reused = 0;
    let defs: Map<&str, &Function> = functions
        .clone()
        .map(|(name, f, _)| (name.as_str(), f))
        .collect();
    for (name, f, memo) in functions {
        let name = name.as_str();
        let required = gates.contains(name);
        let reuse = !required && program[name].deps.is_empty();
        if reuse {
            if let Some((status, summary)) = memo.get() {
                reused += 1;
                if *status == "proved" {
                    proved += 1
                }
                if *status != "no_contract" {
                    entries.push(summary.clone())
                }
                continue;
            }
        }
        if !required {
            if f.ensures.is_empty() && !has_assertion(&f.body) {
                if reuse {
                    let _ = memo.set(("no_contract", String::new()));
                }
                continue;
            }
            if let Some(pos) = narrowing_call(f, &defs) {
                entries.push(proof::unproved_argument(name, pos));
                continue;
            }
        }
        let report = if required {
            proof::checked_in(name, f, program, &defs)
        } else {
            proof::analyze_in(name, f, &defs)
        };
        if required && (report.status != "proved" || f.ensures.is_empty()) {
            let cause = if f.ensures.is_empty() {
                "missing_frozen_postcondition"
            } else {
                report.reason
            };
            let mut err = Error::new(
                "E_UNPROVEN",
                report.pos,
                format!("required static contract was not proved: {cause}"),
            )
            .at(name);
            err.witness = report.witness;
            return Err(err);
        }
        if reuse {
            let _ = memo.set((
                report.status,
                if report.status == "no_contract" {
                    String::new()
                } else {
                    report.brief()
                },
            ));
        }
        if report.status == "no_contract" {
            continue;
        }
        if report.status == "proved" {
            proved += 1
        }
        entries.push(report.brief());
    }
    let summary = format!(
        r#""static_proved":{proved},"static_unknown":{},"static_no_contract":{},"static_required":{}"#,
        entries.len() - proved,
        program.len() - entries.len(),
        gates.len()
    );
    let names: Vec<_> = gates.iter().cloned().collect();
    Ok((
        summary,
        format!(
            r#""static_gates":{},"static_proofs":[{}]"#,
            crate::list(&names),
            entries.join(",")
        ),
        reused,
    ))
}

pub fn context(
    inputs: &Sources,
    program: &Program<'_>,
    name: &str,
    types: &crate::data::Types,
) -> DResult<String> {
    let error = || Error::new("E_ENTRY", Pos::default(), "missing context target").at(name);
    let code = program.get(name).ok_or_else(error)?;
    let source = |q: &str| -> DResult<(&str, usize, std::ops::Range<usize>)> {
        let (m, f) = q.split_once('.').ok_or_else(error)?;
        let src = inputs.get(m).ok_or_else(error)?;
        let (at, body) = crate::patch::declaration(src, f).map_err(|_| error())?;
        Ok((src, at, body))
    };
    let (s, at, b) = source(name)?;
    let mut deps = vec![];
    let mut budget = 32 * 1024usize;
    for q in code.deps.iter().take(64) {
        let (src, start, range) = source(q)?;
        let text = src[start..range.start].trim();
        if text.len() > budget {
            break;
        }
        budget -= text.len();
        deps.push(format!(
            r#"{{"function":{},"declaration":{}}}"#,
            quoted(q),
            quoted(text)
        ));
    }
    let omitted = code.deps.len() - deps.len();
    let gates = gates(&inputs["checks"])?;
    Ok(format!(
        r#""declaration":{},"body":{},"dependencies":[{}],"dependencies_omitted":{omitted},"types":{},"proof_required":{}"#,
        quoted(s[at..b.start].trim()),
        quoted(&s[b]),
        deps.join(","),
        types.description(),
        gates.contains(name)
    ))
}
