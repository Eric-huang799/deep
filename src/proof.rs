//! Conservative checker for typechecked scalar functions. Nothing in this
//! module replaces the runtime checks. A successful report is conditional on
//! the function's own preconditions, never a claim about the entire project.
mod domain;
mod paths;
mod replay;
mod solver;

use crate::{model::*, quoted};
use paths::Checker;
use std::collections::{BTreeMap, BTreeSet};
type Definitions<'a> = BTreeMap<&'a str, &'a Function>;

const SITE_LIMIT: usize = 128;
type Region = Vec<(i64, i64)>;
type Stop = (Pos, &'static str);
type Analysis<T> = Result<T, Stop>;

#[derive(Clone)]
struct Site {
    kind: &'static str,
    pos: Pos,
    visits: usize,
}

pub struct Report {
    name: String,
    pub status: &'static str,
    pub reason: &'static str,
    pub pos: Pos,
    sites: Vec<Site>,
    steps: usize,
    returns: usize,
    arithmetic: usize,
    regions: Vec<Region>,
    loops: Vec<String>,
    callee_checks: usize,
    call_depth: usize,
    search: Option<solver::Search>,
    pub witness: Option<Witness>,
    hint: Option<Vec<i64>>,
    failure: Option<(String, &'static str)>,
    replay: Option<String>,
    samples: Vec<String>,
    calls: BTreeSet<String>,
}

impl Report {
    /// The top-level verdict callers should branch on. `unknown` is never a
    /// proof; a witness makes the result refuted.
    pub fn verdict(&self) -> &'static str {
        if self.status == "proved" {
            "proved"
        } else if self.status == "no_contract" {
            "no_contract"
        } else if self.witness.is_some() {
            "refuted"
        } else {
            "unknown"
        }
    }
    pub fn proved(&self) -> bool {
        self.status == "proved"
    }
    /// One actionable next step. It never claims more than the analysis
    /// established, and it is absent once the property is proved.
    pub fn suggestion(&self) -> Option<&'static str> {
        if self.status == "proved" {
            return None;
        }
        Some(match self.reason {
            "no_postcondition_or_assertion" => {
                "add an ensures clause or an assert to have a property to prove"
            }
            "postcondition_not_implied" | "assertion_not_implied" => {
                "a counterexample violates the property: strengthen requires, relax ensures, or add a proven loop invariant/helper function"
            }
            "callee_precondition_not_implied" => {
                "a call may violate its requires: strengthen the caller's requires/ensures or guard the call"
            }
            "callee_postcondition_not_implied" | "callee_assertion_not_implied" => {
                "the callee's property is not implied here: add a proven fact at the call site or strengthen the surrounding contract"
            }
            "possible_overflow" => {
                "arithmetic can overflow: bound the inputs in requires or rewrite the expression"
            }
            "loop_invariant_not_inductive" | "loop_invariant_not_implied"
            | "loop_direction_not_implied" => {
                "the loop facts are incomplete: add or strengthen a loop invariant; the result is not a proof"
            }
            "unsupported_call" | "unsupported_callee_type" | "unsupported_loop" => {
                "this construct is outside the supported proof fragment; review it manually or extract a supported helper"
            }
            "site_limit" | "path_limit" | "step_limit" | "node_limit" | "binding_limit"
            | "region_limit" | "call_limit" | "loop_limit" | "replay_fuel_limit" | "fuel_used"
            | "incomplete" => {
                "the analysis budget was exceeded, so this is unknown rather than proved: simplify the function, add bounds, or split helpers"
            }
            "replay_disagrees" => {
                "the VM replay disagreed with the solver: treat the property as unknown and report this"
            }
            "missing_return" | "missing_site" => {
                "a return path or obligation site is missing from the analysis: restructure the function so every path is visible"
            }
            "unknown_binding" => {
                "the property mentions a binding the analysis could not model; simplify the expression"
            }
            _ => "the property is not proved; inspect the obligations, add bounds or helpers, and try again",
        })
    }
    fn fields(&self) -> String {
        let method = if self.search.is_some() {
            "partition-v1"
        } else if !self.loops.is_empty() {
            "induction-v1"
        } else {
            "interval-v2"
        };
        format!(
            r#""function":{},"status":"{}","method":"{method}","reason":"{}","line":{},"column":{}"#,
            quoted(&self.name),
            self.status,
            self.reason,
            self.pos.line,
            self.pos.col,
        )
    }
    pub fn brief(&self) -> String {
        let replay = self
            .replay
            .as_ref()
            .map_or_else(String::new, |v| format!(r#","vm_replay":{v}"#));
        let mut out = self.fields();
        if let Some(search) = &self.search {
            out += &format!(r#","solver":{}"#, search.summary());
        }
        if self.call_depth > 0 {
            out += &format!(
                r#","call_depth":{},"callee_checks":{}"#,
                self.call_depth, self.callee_checks
            );
        }
        if !self.loops.is_empty() {
            out += &format!(r#","loop_count":{}"#, self.loops.len());
        }
        if let (Some(w), Some((at, code))) = (&self.witness, &self.failure) {
            let args = w.args.iter().map(Value::json).collect::<Vec<_>>().join(",");
            let result = w
                .result
                .as_ref()
                .map_or_else(|| "null".to_owned(), Value::json);
            out += &format!(
                r#","counterexample":{{"function":{},"args":[{args}],"result":{result},"failing_function":{},"code":{}}}"#,
                quoted(&self.name),
                quoted(at),
                quoted(code)
            );
        }
        format!("{{{out}{replay}}}")
    }
    pub fn json(&self) -> String {
        let mut sites = Vec::with_capacity(self.sites.len() + 1);
        for site in &self.sites {
            // Per-path successes are deliberately *not* reported as proved
            // if analysis later failed on another path.
            let status = match (self.status, site.visits, site.kind) {
                ("proved", 0, _) => "unreachable",
                ("proved", _, "requires") => "assumed",
                ("proved", _, _) => "proved",
                _ => "unknown",
            };
            sites.push(format!(
                r#"{{"kind":"{}","line":{},"column":{},"status":"{status}","visits":{}}}"#,
                site.kind, site.pos.line, site.pos.col, site.visits,
            ));
        }
        if self.status != "no_contract" {
            let status = if self.status == "proved" {
                "proved"
            } else {
                "unknown"
            };
            sites.push(format!(
                r#"{{"kind":"arithmetic_safety","status":"{status}","operations":{}}}"#,
                self.arithmetic,
            ));
        }
        let mut json = self.brief();
        json.pop();
        let calls: Vec<_> = self.calls.iter().map(|s| quoted(s)).collect();
        json += &format!(r#","leaf_functions":[{}]"#, calls.join(","));
        json += &format!(r#","loop_invariants":[{}]"#, self.loops.join(","));
        // The suggestion is an addition to the full prove report only. The
        // brief form is embedded in evidence, whose bytes must stay stable
        // across evidence-compatible versions (0.9.0 through 0.12.0).
        if let Some(hint) = self.suggestion() {
            json += &format!(r#","suggestion":{}"#, quoted(hint));
        }
        if let Some(search) = &self.search {
            json += &format!(r#","partitions":[{}]"#, search.trace.join(","));
        }
        if self.replay.is_some() {
            let regions: Vec<_> = self
                .regions
                .iter()
                .map(|row| {
                    let bounds: Vec<_> =
                        row.iter().map(|(lo, hi)| format!("[{lo},{hi}]")).collect();
                    format!("[{}]", bounds.join(","))
                })
                .collect();
            json += &format!(r#","input_regions":[{}]"#, regions.join(","));
            json += &format!(r#","vm_samples":[{}]"#, self.samples.join(","));
        }
        format!(
            r#"{json},"steps":{},"return_paths":{},"obligations":[{}]}}"#,
            self.steps,
            self.returns,
            sites.join(","),
        )
    }
    fn add(&mut self, kind: &'static str, pos: Pos) -> Analysis<()> {
        if self.sites.len() >= SITE_LIMIT {
            return Err((pos, "site_limit"));
        }
        self.sites.push(Site {
            kind,
            pos,
            visits: 0,
        });
        Ok(())
    }
    fn assertions(&mut self, body: &[Stmt]) -> Analysis<()> {
        for s in body {
            match &s.kind {
                StmtKind::Assert(e) => self.add("assert", e.pos)?,
                StmtKind::If(_, yes, no) => {
                    self.assertions(yes)?;
                    self.assertions(no)?;
                }
                StmtKind::While(_, sub) => self.assertions(sub)?,
                _ => (),
            }
        }
        Ok(())
    }
    fn check<'a>(&mut self, f: &'a Function, defs: &Definitions<'a>) -> Analysis<()> {
        for pre in &f.requires {
            self.add("requires", pre.pos)?;
        }
        self.assertions(&f.body)?;
        for post in &f.ensures {
            self.add("ensures", post.pos)?;
        }
        if self.sites.iter().all(|s| s.kind == "requires") {
            self.status = "no_contract";
            self.reason = "no_postcondition_or_assertion";
            return Ok(());
        }
        self.solve(f, defs, None)
    }
    fn solve<'a>(
        &mut self,
        f: &'a Function,
        defs: &Definitions<'a>,
        region: Option<&Region>,
    ) -> Analysis<()> {
        Checker::new(self, f, defs).run(region)?;
        if self.returns == 0
            || !self
                .sites
                .iter()
                .any(|s| s.kind != "requires" && s.visits != 0)
        {
            return Err((f.pos, "no_reachable_obligation"));
        }
        self.status = "proved";
        self.reason = "all_reachable_obligations";
        Ok(())
    }
}

pub fn unproved_argument(name: &str, pos: Pos) -> String {
    let mut r = blank(name, pos);
    r.reason = "callee_precondition_not_implied";
    r.brief()
}

#[cfg(test)]
fn analyze(name: &str, f: &Function) -> Report {
    analyze_in(name, f, &BTreeMap::new())
}

pub fn analyze_in<'a>(name: &str, f: &'a Function, defs: &Definitions<'a>) -> Report {
    let mut report = blank(name, f.pos);
    if let Err((pos, reason)) = report.check(f, defs) {
        report.status = "unknown";
        report.reason = reason;
        report.pos = pos;
    }
    report
}

fn blank(name: &str, pos: Pos) -> Report {
    Report {
        name: name.to_owned(),
        status: "unknown",
        reason: "incomplete",
        pos,
        loops: Vec::new(),
        search: None,
        witness: None,
        hint: None,
        failure: None,
        call_depth: 0,
        callee_checks: 0,
        sites: Vec::new(),
        steps: 0,
        returns: 0,
        arithmetic: 0,
        regions: Vec::new(),
        replay: None,
        samples: Vec::new(),
        calls: BTreeSet::new(),
    }
}

#[cfg(test)]
fn checked(name: &str, f: &Function, program: &BTreeMap<String, &crate::bytecode::Code>) -> Report {
    checked_in(name, f, program, &BTreeMap::new())
}

pub fn checked_in<'a>(
    name: &str,
    f: &'a Function,
    program: &std::collections::BTreeMap<String, &crate::bytecode::Code>,
    defs: &Definitions<'a>,
) -> Report {
    let mut r = analyze_in(name, f, defs);
    if r.status == "unknown" {
        solver::refine(&mut r, f, defs, program);
    }
    if r.status == "proved" {
        if let Err((pos, reason)) = replay::verify(&mut r, f, program) {
            r.status = "unknown";
            r.reason = reason;
            r.pos = pos;
        }
    }
    r
}

#[cfg(test)]
mod properties;
#[cfg(test)]
mod tests;
