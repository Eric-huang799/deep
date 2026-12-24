//! Branch-and-prune over inclusive integer boxes. Only independent abstract
//! checks of every surviving cell can establish a certificate. VM queries
//! only produce counterexamples or veto the result in the replay phase.
use super::*;
use crate::bytecode::{self, Code};

const NODES: usize = 511;
const STEPS: usize = 131_072;
const WITNESS_FUEL: u64 = 65_536;

#[derive(Default)]
pub(super) struct Search {
    nodes: usize,
    proved: usize,
    excluded: usize,
    steps: usize,
    probes: usize,
    end: &'static str,
    pub trace: Vec<String>,
}

impl Search {
    pub fn summary(&self) -> String {
        let hash = crate::digest::hash(self.trace.join("\n").as_bytes());
        format!(
            r#"{{"outcome":"{}","nodes":{},"proved_boxes":{},"excluded_boxes":{},"steps":{},"vm_probes":{},"sha256":"{}"}}"#,
            self.end, self.nodes, self.proved, self.excluded, self.steps, self.probes, hash
        )
    }

    fn record(&mut self, region: &Region, kind: &str) {
        let bounds = region
            .iter()
            .map(|(lo, hi)| format!("[{lo},{hi}]"))
            .collect::<Vec<_>>()
            .join(",");
        self.trace
            .push(format!(r#"{{"bounds":[{bounds}],"outcome":"{kind}"}}"#));
    }
}

fn bisect(mut a: Region) -> Option<(Region, Region)> {
    let (i, &(lo, hi)) = a
        .iter()
        .enumerate()
        .max_by_key(|(_, (lo, hi))| *hi as i128 - *lo as i128)?;
    if lo >= hi {
        return None;
    }
    let mid = ((lo as i128 + hi as i128).div_euclid(2)) as i64;
    let mut b = a.clone();
    a[i].1 = mid;
    b[i].0 = mid + 1;
    Some((a, b))
}

fn trial<'a>(
    r: &mut Report,
    f: &Function,
    program: &BTreeMap<String, &'a Code>,
    point: Vec<i64>,
    fuel: &mut u64,
    tried: &mut BTreeSet<Vec<i64>>,
) -> bool {
    if *fuel == 0 || tried.len() >= 96 || !tried.insert(point.clone()) {
        return false;
    }
    let args: Vec<Value> = point
        .iter()
        .zip(&f.params)
        .map(|(&n, (_, ty))| {
            if *ty == Ty::Bool {
                Value::Bool(n == 1)
            } else {
                Value::I64(n)
            }
        })
        .collect();
    let Err(e) = bytecode::run(program, &r.name, args.clone(), fuel) else {
        return false;
    };
    if !matches!(
        e.code,
        "E_ENSURES" | "E_ASSERT" | "E_OVERFLOW" | "E_DIV_ZERO"
    ) && !(e.code == "E_REQUIRES" && e.context != r.name)
    {
        return false;
    }
    let result = if e.context == r.name {
        e.witness.and_then(|w| w.result)
    } else {
        None
    };
    r.failure = Some((e.context, e.code));
    r.witness = Some(Witness { args, result });
    true
}

fn fresh(r: &Report, f: &Function) -> Report {
    let mut part = blank(&r.name, f.pos);
    part.sites = r.sites.iter().map(|s| Site { visits: 0, ..*s }).collect();
    part
}

fn can_refine(reason: &str) -> bool {
    matches!(
        reason,
        "unsupported_precondition"
            | "assertion_not_implied"
            | "postcondition_not_implied"
            | "callee_precondition_not_implied"
            | "callee_postcondition_not_implied"
            | "callee_assertion_not_implied"
            | "possible_zero_divisor"
            | "possible_overflow"
            | "loop_direction_not_implied"
    )
}

pub(super) fn refine<'a>(
    r: &mut Report,
    f: &'a Function,
    defs: &Definitions<'a>,
    program: &BTreeMap<String, &Code>,
) {
    if !can_refine(r.reason) || f.params.len() > 8 {
        return;
    }
    let mut search = Search::default();
    let mut combined = fresh(r, f);
    let exact = !r.regions.is_empty();
    let mut todo = if exact {
        // The fast pass admitted exactly these input regions. Keep their
        // compact representation for independent runtime replay.
        combined.regions = r.regions.clone();
        r.regions.clone()
    } else {
        let mut seed = fresh(r, f);
        let Ok(outer) = Checker::new(&mut seed, f, defs).bounds() else {
            return;
        };
        search.steps += seed.steps;
        vec![outer]
    };
    let mut fuel = WITNESS_FUEL;
    let mut tried = BTreeSet::new();
    let outcome = loop {
        let Some(cell) = todo.pop() else {
            break if search.proved == 0 {
                "empty"
            } else {
                "covered"
            };
        };
        if search.nodes >= NODES {
            break "node_limit";
        }
        search.nodes += 1;
        let mut part = fresh(r, f);
        let result = part.solve(f, defs, Some(&cell));
        search.steps += part.steps;
        if search.steps > STEPS {
            break "step_limit";
        }
        match result {
            Ok(()) => {
                if !exact {
                    combined.regions.extend(part.regions);
                    if combined.regions.len() > 128 {
                        break "region_limit";
                    }
                }
                if combined.loops.len() + part.loops.len() > 32 {
                    break "loop_limit";
                }
                combined.loops.extend(part.loops);
                combined.calls.extend(part.calls);
                combined.callee_checks += part.callee_checks;
                combined.call_depth = combined.call_depth.max(part.call_depth);
                combined.returns += part.returns;
                combined.arithmetic += part.arithmetic;
                for (s, t) in combined.sites.iter_mut().zip(part.sites) {
                    s.visits += t.visits;
                }
                search.record(&cell, "proved");
                search.proved += 1;
            }
            Err((_, "empty_precondition")) => {
                search.record(&cell, "excluded");
                search.excluded += 1;
            }
            Err((_, why)) => {
                if !can_refine(why) {
                    break "unsupported";
                }
                let low = cell.iter().map(|v| v.0).collect::<Vec<_>>();
                let high = cell.iter().map(|v| v.1).collect::<Vec<_>>();
                let zero = cell
                    .iter()
                    .map(|&(a, b)| 0i64.clamp(a, b))
                    .collect::<Vec<_>>();
                let hint = part.hint.take();
                if hint
                    .into_iter()
                    .chain([low, high, zero])
                    .any(|args| trial(r, f, program, args, &mut fuel, &mut tried))
                {
                    search.record(&cell, "counterexample");
                    break "counterexample";
                }
                let Some((a, b)) = bisect(cell) else {
                    break "unresolved_singleton";
                };
                todo.push(b);
                todo.push(a);
            }
        }
    };
    search.probes = tried.len();
    search.end = outcome;
    if outcome == "covered" {
        combined.status = "proved";
        combined.reason = "all_partitions_proved";
        combined.steps = r.steps;
        *r = combined;
    }
    r.steps += search.steps;
    r.search = Some(search);
}
