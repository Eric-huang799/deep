//! Path-sensitive transfer for scalar contracts and counted loops. Boolean
//! operators are split in evaluation order to preserve short-circuit checks.
use super::{
    domain::{Abs, Env},
    Analysis, Definitions, Region, Report,
};
use crate::model::*;

#[path = "induction.rs"]
mod induction;

const STEPS: usize = 4096;
const PATHS: usize = 64;
const SLOTS: usize = 96;

type States<'a> = Vec<Env<'a>>;
type Split<'a> = (States<'a>, States<'a>);

pub(super) struct Checker<'a, 'r> {
    report: &'r mut Report,
    fun: &'a Function,
    paths: usize,
    defs: &'r Definitions<'a>,
    frames: Vec<String>,
    offset: usize,
    returned: Option<Abs>,
    contract: bool,
}

fn slot(env: &Env<'_>, name: &str, pos: Pos) -> Analysis<usize> {
    env.iter()
        .rposition(|(n, _)| *n == name)
        .ok_or((pos, "unknown_binding"))
}

fn scalar(t: Ty) -> bool {
    matches!(t, Ty::I64 | Ty::Bool)
}

fn reversed(op: &str) -> &str {
    match op {
        "<" => ">",
        "<=" => ">=",
        ">" => "<",
        ">=" => "<=",
        other => other,
    }
}

impl<'a, 'r> Checker<'a, 'r> {
    pub fn new(report: &'r mut Report, fun: &'a Function, defs: &'r Definitions<'a>) -> Self {
        Self {
            frames: vec![report.name.clone()],
            report,
            fun,
            paths: 1,
            defs,
            offset: 0,
            returned: None,
            contract: true,
        }
    }

    fn step(&mut self, pos: Pos) -> Analysis<()> {
        if self.report.steps >= STEPS {
            return Err((pos, "step_limit"));
        }
        self.report.steps += 1;
        Ok(())
    }

    fn visit(&mut self, kind: &'static str, pos: Pos, n: usize) -> Analysis<()> {
        if self.frames.len() > 1 {
            self.report.callee_checks += n;
            return Ok(());
        }
        let site = self
            .report
            .sites
            .iter_mut()
            .find(|s| s.pos == pos && s.kind == kind)
            .ok_or((pos, "missing_site"))?;
        site.visits += n;
        Ok(())
    }

    fn inputs(&mut self, region: Option<&Region>, exact: bool) -> Analysis<States<'a>> {
        let f = self.fun;
        if !scalar(f.ret) || f.params.iter().any(|(_, t)| !scalar(*t)) {
            return Err((f.pos, "unsupported_type"));
        }
        if f.params.len() >= SLOTS {
            return Err((f.pos, "binding_limit"));
        }
        let mut params = Vec::with_capacity(f.params.len());
        for (i, (name, ty)) in f.params.iter().enumerate() {
            let mut v = Abs::parameter(i, *ty == Ty::Bool);
            if let Some(bounds) = region {
                let (lo, hi) = bounds[i];
                v = v
                    .clipped(lo as i128, hi as i128)
                    .ok_or((f.pos, "empty_precondition"))?;
            }
            params.push((name.as_str(), v));
        }
        let mut active = vec![params];
        for pre in &f.requires {
            self.visit("requires", pre.pos, active.len())?;
            active = self.split(pre, active, exact)?.0;
            if active.is_empty() {
                return Err((pre.pos, "empty_precondition"));
            }
        }
        Ok(active)
    }

    // Widen unresolved relational guards to both arms. We use the hull
    // only to seed the partitioner, never to certify an admissible input.
    pub fn bounds(mut self) -> Analysis<Region> {
        let envs = self.inputs(None, false)?;
        let mut region: Region = envs[0]
            .iter()
            .map(|(_, a)| (a.lo as i64, a.hi as i64))
            .collect();
        for env in &envs[1..] {
            for ((lo, hi), (_, v)) in region.iter_mut().zip(env) {
                *lo = (*lo).min(v.lo as i64);
                *hi = (*hi).max(v.hi as i64);
            }
        }
        Ok(region)
    }

    pub fn run(mut self, region: Option<&Region>) -> Analysis<()> {
        let f = self.fun;
        let active = self.inputs(region, true)?;
        self.report.regions = active
            .iter()
            .map(|env| {
                env.iter()
                    .map(|(_, a)| (a.lo as i64, a.hi as i64))
                    .collect()
            })
            .collect();
        self.contract = false;
        if !self.block(&f.body, active)?.is_empty() {
            return Err((f.pos, "missing_return"));
        }
        Ok(())
    }

    fn block(&mut self, body: &'a [Stmt], mut active: States<'a>) -> Analysis<States<'a>> {
        let Some(first) = active.first() else {
            return Ok(active);
        };
        let outer = first.len();
        for stmt in body {
            if active.is_empty() {
                break;
            }
            for _ in &active {
                self.step(stmt.pos)?;
            }
            match &stmt.kind {
                StmtKind::Let(name, _, e) => {
                    for env in &mut active {
                        if env.len() >= SLOTS {
                            return Err((stmt.pos, "binding_limit"));
                        }
                        let v = self.eval(e, env)?;
                        env.push((name.as_str(), v));
                    }
                }
                StmtKind::Assign(name, e) => {
                    for env in &mut active {
                        let index = slot(env, name, stmt.pos)?;
                        if index < self.offset + self.fun.params.len() {
                            return Err((stmt.pos, "mutable_parameter"));
                        }
                        env[index].1 = self.eval(e, env)?;
                    }
                }
                StmtKind::If(e, yes, no) => {
                    let (t, f) = self.split(e, active, false)?;
                    active = self.block(yes, t)?;
                    active.extend(self.block(no, f)?);
                }
                StmtKind::Assert(e) => {
                    active = self.require("assert", e, active)?;
                }
                StmtKind::Return(e) => {
                    for env in &mut active {
                        let v = self.eval(e, env)?;
                        // The postcondition scope excludes locals, including
                        // locals declared in an outer block.
                        env.truncate(self.offset + self.fun.params.len());
                        if self.frames.len() > 1 {
                            self.returned = Some(self.returned.map_or(v, |r| r.hull(v)));
                        }
                        env.push(("result", v));
                    }
                    if self.frames.len() == 1 {
                        self.report.returns += active.len();
                    }
                    self.contract = true;
                    for post in &self.fun.ensures {
                        active = self.require("ensures", post, active)?;
                    }
                    self.contract = false;
                    active.clear();
                }
                StmtKind::While(test, body) => {
                    for env in &mut active {
                        self.induct(test, body, stmt.pos, env)?;
                    }
                }
                StmtKind::Break => return Err((stmt.pos, "unsupported_loop")),
            }
        }
        for env in &mut active {
            env.truncate(outer);
        }
        Ok(active)
    }

    fn require(
        &mut self,
        kind: &'static str,
        e: &'a Expr,
        states: States<'a>,
    ) -> Analysis<States<'a>> {
        self.visit(kind, e.pos, states.len())?;
        let (ok, fail) = self.split(e, states, false)?;
        if !fail.is_empty() || ok.is_empty() {
            // A failing abstract branch may be spurious. Offer its lower
            // corner only as an input to an independent VM check.
            if self.frames.len() == 1 {
                self.report.hint = fail.first().map(|env| {
                    env.iter()
                        .take(self.fun.params.len())
                        .map(|(_, a)| a.lo as i64)
                        .collect()
                });
            }
            return Err((
                e.pos,
                if kind == "assert" {
                    "assertion_not_implied"
                } else {
                    "postcondition_not_implied"
                },
            ));
        }
        Ok(ok)
    }

    // Evaluate the actual implementation, including every reachable return,
    // at the caller's abstract arguments. Keep immutable inputs at the start
    // of the environment so relations can survive multiple module boundaries.
    fn call(&mut self, name: &str, args: &'a [Expr], pos: Pos, env: &Env<'a>) -> Analysis<Abs> {
        if self.contract || name.starts_with("native.") {
            return Err((pos, "unsupported_call"));
        }
        let module = self
            .frames
            .last()
            .and_then(|s| s.split_once('.'))
            .ok_or((pos, "unsupported_call"))?
            .0;
        let full = if name.contains('.') {
            name.to_string()
        } else {
            format!("{module}.{name}")
        };
        if self.frames.contains(&full) {
            return Err((pos, "unsupported_call"));
        }
        if self.frames.len() >= 7 {
            return Err((pos, "call_limit"));
        }
        let f = *self
            .defs
            .get(full.as_str())
            .ok_or((pos, "unsupported_call"))?;
        if !scalar(f.ret)
            || f.params.iter().any(|(_, t)| !scalar(*t))
            || f.params.len() != args.len()
        {
            return Err((pos, "unsupported_callee_type"));
        }
        if env.len() + args.len() >= SLOTS {
            return Err((pos, "binding_limit"));
        }
        let mut frame = env.clone();
        for (arg, (param, _)) in args.iter().zip(&f.params) {
            frame.push((param.as_str(), self.eval(arg, env)?));
        }
        let mut frames = self.frames.clone();
        frames.push(full.clone());
        self.report.call_depth = self.report.call_depth.max(frames.len() - 1);
        let mut child = Checker {
            report: self.report,
            fun: f,
            defs: self.defs,
            frames,
            offset: env.len(),
            paths: self.paths,
            returned: None,
            contract: true,
        };
        let mut active = vec![frame];
        for pre in &f.requires {
            child.visit("requires", pre.pos, active.len())?;
            let (ok, fail) = child
                .split(pre, active, false)
                .map_err(|(_, why)| (pos, why))?;
            if ok.is_empty() || !fail.is_empty() {
                return Err((pos, "callee_precondition_not_implied"));
            }
            active = ok;
        }
        child.contract = false;
        let rest = child.block(&f.body, active).map_err(|(_, why)| {
            (
                pos,
                match why {
                    "postcondition_not_implied" => "callee_postcondition_not_implied",
                    "assertion_not_implied" => "callee_assertion_not_implied",
                    other => other,
                },
            )
        })?;
        if !rest.is_empty() {
            return Err((pos, "missing_return"));
        }
        self.paths = child.paths;
        let value = child.returned.ok_or((pos, "missing_return"))?;
        self.report.calls.insert(full);
        Ok(value)
    }

    fn eval(&mut self, e: &'a Expr, env: &Env<'a>) -> Analysis<Abs> {
        self.step(e.pos)?;
        match &e.kind {
            ExprKind::Lit(Value::I64(n)) => Ok(Abs::constant(*n as i128)),
            ExprKind::Lit(Value::Bool(b)) => Ok(Abs::truth(Some(*b))),
            ExprKind::Lit(_) => Err((e.pos, "unsupported_type")),
            ExprKind::Call(name, args) => self.call(name, args, e.pos, env),
            ExprKind::Var(name) => Ok(env[slot(env, name, e.pos)?].1),
            ExprKind::Unary(op, x) => {
                let v = self.eval(x, env)?;
                let a = match op.as_str() {
                    "!" => Abs::constant(1),
                    "-" => {
                        self.report.arithmetic += 1;
                        Abs::constant(0)
                    }
                    _ => return Err((e.pos, "unsupported_operation")),
                };
                a.arithmetic(v, "-", env, e.pos)
            }
            ExprKind::Binary(op, ..) if matches!(op.as_str(), "&&" | "||") => {
                let (yes, no) = self.split(e, vec![env.clone()], false)?;
                match (yes.is_empty(), no.is_empty()) {
                    (true, true) => Err((e.pos, "inconsistent_bounds")),
                    (a, b) => Ok(Abs::truth(if a || b { Some(b) } else { None })),
                }
            }
            ExprKind::Binary(op, lhs, rhs) => {
                let a = self.eval(lhs, env)?;
                let b = self.eval(rhs, env)?;
                match op.as_str() {
                    "+" | "-" | "*" | "/" | "%" => {
                        self.report.arithmetic += 1;
                        a.arithmetic(b, op, env, e.pos)
                    }
                    _ => Ok(Abs::truth(a.compare(b, op, env, e.pos)?)),
                }
            }
        }
    }

    fn split(&mut self, e: &'a Expr, states: States<'a>, pre: bool) -> Analysis<Split<'a>> {
        if states.is_empty() {
            return Ok((vec![], vec![]));
        }
        self.step(e.pos)?;
        match &e.kind {
            ExprKind::Unary(op, sub) if op == "!" => {
                let (t, f) = self.split(sub, states, pre)?;
                return Ok((f, t));
            }
            ExprKind::Binary(op, lhs, rhs) if op == "&&" => {
                let (t, mut f) = self.split(lhs, states, pre)?;
                let (tt, tf) = self.split(rhs, t, pre)?;
                f.extend(tf);
                return Ok((tt, f));
            }
            ExprKind::Binary(op, lhs, rhs) if op == "||" => {
                let (mut t, f) = self.split(lhs, states, pre)?;
                let (ft, ff) = self.split(rhs, f, pre)?;
                t.extend(ft);
                return Ok((t, ff));
            }
            _ => (),
        }
        let (mut yes, mut no) = (Vec::new(), Vec::new());
        for env in states {
            let before = yes.len() + no.len();
            let (answer, cut) = match &e.kind {
                ExprKind::Binary(op, lhs, rhs) => {
                    let a = self.eval(lhs, &env)?;
                    let b = self.eval(rhs, &env)?;
                    let answer = a.compare(b, op, &env, e.pos)?;
                    let cut = match (&lhs.kind, &rhs.kind) {
                        (ExprKind::Var(n), _) if b.exact() => Some((n, op.as_str(), b.lo)),
                        (_, ExprKind::Var(n)) if a.exact() => Some((n, reversed(op), a.lo)),
                        _ => None,
                    };
                    (answer, cut)
                }
                _ => {
                    let v = self.eval(e, &env)?;
                    let cut = if let ExprKind::Var(n) = &e.kind {
                        Some((n, "==", 1))
                    } else {
                        None
                    };
                    (v.exact().then_some(v.lo == 1), cut)
                }
            };
            if let Some(v) = answer {
                if v {
                    yes.push(env);
                } else {
                    no.push(env);
                }
            } else if let Some((n, op, k)) = cut {
                // Partition the integer interval exactly at the condition.
                // The +/-1 endpoints use i128 even for I64::MIN and MAX.
                let idx = slot(&env, n, e.pos)?;
                let v = env[idx].1;
                let mut push = |lo, hi, t| {
                    if let Some(piece) = v.clipped(lo, hi) {
                        let mut next = env.clone();
                        next[idx].1 = piece;
                        if t {
                            yes.push(next);
                        } else {
                            no.push(next);
                        }
                    }
                };
                match op {
                    "<" | ">=" => {
                        push(v.lo, k - 1, op == "<");
                        push(k, v.hi, op == ">=");
                    }
                    "<=" | ">" => {
                        push(v.lo, k, op == "<=");
                        push(k + 1, v.hi, op == ">");
                    }
                    "==" | "!=" => {
                        push(v.lo, k - 1, op == "!=");
                        push(k, k, op == "==");
                        push(k + 1, v.hi, op == "!=");
                    }
                    _ => return Err((e.pos, "unsupported_comparison")),
                }
            } else if pre {
                // Never turn an unrecognized (possibly contradictory)
                // precondition into a vacuous certificate of success.
                return Err((e.pos, "unsupported_precondition"));
            } else {
                // Body conditions may overapproximate by exploring both arms.
                yes.push(env.clone());
                no.push(env);
            }
            let count = yes.len() + no.len() - before;
            if count == 0 {
                return Err((e.pos, "inconsistent_bounds"));
            }
            self.paths += count - 1;
            if self.paths > PATHS {
                return Err((e.pos, "path_limit"));
            }
        }
        Ok((yes, no))
    }
}
