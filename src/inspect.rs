//! Explicit finite domains and static call-graph queries. A finite search
//! makes no claim about inputs outside its box or about universal proofs.
use crate::{bytecode::Code, list, model::*, quoted};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
const LIMIT: usize = 4096;
fn invalid(reason: &str) -> Error {
    Error::new("E_DOMAIN", Pos::default(), reason)
}
#[derive(Debug)]
pub struct Range {
    name: String,
    bounds: Vec<(i64, i64)>,
    property: bool,
    size: usize,
}
impl Range {
    pub fn is_property(&self, name: &str) -> bool {
        self.name == name && self.property
    }
    pub fn parse(args: &[&str], property: bool, sigs: &BTreeMap<String, Sig>) -> DResult<Self> {
        let Some((&name, values)) = args.split_first() else {
            return Err(invalid("missing function"));
        };
        let sig = sigs
            .get(name)
            .ok_or_else(|| invalid("unknown qualified function").at(name))?;
        if !matches!(values.len(), 2 | 4)
            || 2 * sig.params.len() != values.len()
            || sig.params.iter().any(|t| *t != Ty::I64)
        {
            return Err(invalid(
                "expected one or two I64 parameters and one inclusive pair of bounds per parameter",
            )
            .at(name));
        }
        if property && sig.ret != Ty::Bool {
            return Err(invalid("property must return Bool").at(name));
        }
        let mut size = 1usize;
        let mut bounds = vec![];
        for pair in values.chunks_exact(2) {
            let num = |s: &str| {
                s.parse::<i64>()
                    .map_err(|_| invalid("invalid I64 boundary").at(name))
            };
            let (lo, hi) = (num(pair[0])?, num(pair[1])?);
            let width = hi as i128 - lo as i128 + 1;
            if width <= 0 || width > LIMIT as i128 || size * width as usize > LIMIT {
                return Err(
                    invalid("expected an ordered range of at most 4096 input tuples").at(name),
                );
            }
            size *= width as usize;
            bounds.push((lo, hi));
        }
        Ok(Self {
            name: name.into(),
            property,
            bounds,
            size,
        })
    }
    pub fn run(
        &self,
        execute: &mut impl FnMut(&str, Vec<Value>) -> DResult<Value>,
    ) -> DResult<String> {
        let mut checked = 0;
        let second = self.bounds.get(1).copied().unwrap_or((0, 0));
        for a in self.bounds[0].0..=self.bounds[0].1 {
            for b in second.0..=second.1 {
                let mut input = vec![Value::I64(a)];
                if self.bounds.len() == 2 {
                    input.push(Value::I64(b))
                }
                let verdict = match execute(&self.name, input.clone()) {
                    Ok(Value::Bool(false)) if self.property => {
                        Err(
                            Error::new("E_PROPERTY", Pos::default(), "property returned false")
                                .at(&self.name)
                                .with_witness(input.clone(), Some(Value::Bool(false))),
                        )
                    }
                    // Rejecting the top-level input is distinct from calling a
                    // nested function outside its domain. Never suppress the latter.
                    Err(e)
                        if e.code == "E_REQUIRES"
                            && e.context == self.name
                            && e.witness.as_ref().is_some_and(|w| w.args == input) =>
                    {
                        continue
                    }
                    other => other,
                };
                if let Err(mut e) = verdict {
                    e.probe = Some((self.name.clone(), input));
                    return Err(e.at(&self.name));
                }
                checked += 1;
            }
        }
        if checked == 0 {
            return Err(invalid("no input satisfied the target preconditions").at(&self.name));
        }
        let bounds = self
            .bounds
            .iter()
            .map(|(a, b)| format!("[{a},{b}]"))
            .collect::<Vec<_>>()
            .join(",");
        let kind = if self.property { "property" } else { "sweep" };
        Ok(format!(
            r#""kind":"{kind}","function":{},"ranges":[{bounds}],"checked":{checked},"excluded":{},"status":"bounded_pass","proof":"not_proven""#,
            quoted(&self.name),
            self.size - checked
        ))
    }
}
pub fn directives(checks: &str, sigs: &BTreeMap<String, Sig>) -> DResult<Vec<Range>> {
    let mut plans = Vec::new();
    let mut total = 0;
    for (i, line) in checks
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .split(['\n', '\r'])
        .enumerate()
    {
        let Some(comment) = line.trim_start().strip_prefix("//") else {
            continue;
        };
        let mut tokens = comment.split_ascii_whitespace();
        let property = match tokens.next() {
            Some("@sweep") => false,
            Some("@property") => true,
            Some(s) if s.starts_with("@sweep") || s.starts_with("@property") => {
                return Err(invalid("invalid check directive").at("checks"))
            }
            _ => continue,
        };
        let args: Vec<_> = tokens.collect();
        let range = Range::parse(&args, property, sigs).map_err(|mut e| {
            e.pos = Pos {
                line: i + 1,
                col: 1,
            };
            e.at("checks")
        })?;
        total += range.size;
        if total > LIMIT || plans.len() >= 32 {
            return Err(
                invalid("at most 32 directives and 4096 tuples per validation").at("checks"),
            );
        }
        plans.push(range);
    }
    Ok(plans)
}
pub fn impact(program: &BTreeMap<String, &Code>, name: &str, plans: &[Range]) -> DResult<String> {
    if !program.contains_key(name) {
        return Err(Error::new("E_UNKNOWN_NAME", Pos::default(), "unknown function").at(name));
    }
    let mut reverse: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut edges = 0;
    for (caller, code) in program {
        for dest in &code.deps {
            reverse.entry(dest).or_default().push(caller);
            edges += 1;
        }
    }
    let mut queue = VecDeque::from([name]);
    let mut seen = BTreeSet::from([name]);
    let mut recursive = false;
    while let Some(n) = queue.pop_front() {
        for &caller in reverse.get(n).into_iter().flatten() {
            recursive |= caller == name;
            if seen.insert(caller) {
                queue.push_back(caller)
            }
        }
    }
    let tests: Vec<_> = seen
        .iter()
        .filter(|n| n.starts_with("checks.test_"))
        .map(|s| s.to_string())
        .collect();
    let direct: Vec<_> = reverse
        .get(name)
        .into_iter()
        .flatten()
        .map(|s| s.to_string())
        .collect();
    let mut result = format!(
        r#""function":{},"functions":{},"edges":{edges},"direct_count":{},"affected_count":{},"recursive":{recursive},"entry_affected":{},"affected_tests":{}"#,
        quoted(name),
        program.len(),
        direct.len(),
        seen.len(),
        seen.contains("app.main"),
        list(&tests)
    );
    let related: Vec<_> = plans
        .iter()
        .filter(|p| seen.contains(p.name.as_str()))
        .map(|p| p.name.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    result += &format!(r#","affected_range_targets":{}"#, list(&related));
    if !crate::compact() {
        let names: Vec<_> = seen.iter().map(|s| s.to_string()).collect();
        result += &format!(
            r#","direct_callers":{},"affected":{}"#,
            list(&direct),
            list(&names)
        );
    }
    Ok(result)
}
