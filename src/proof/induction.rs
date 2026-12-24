//! Automatic induction for unit-step counted loops. Construct affine
//! invariants for the changed locals, then check both the transfer and the
//! post-loop substitution. The ghost iteration index is never guest code.
use super::*;
use crate::quoted;

fn change(name: &str, e: &Expr) -> Option<i64> {
    let ExprKind::Binary(op, a, b) = &e.kind else {
        return None;
    };
    let variable = |x: &Expr| matches!(&x.kind, ExprKind::Var(n) if n==name);
    let constant = |x: &Expr| match &x.kind {
        ExprKind::Lit(Value::I64(n)) => Some(*n),
        _ => None,
    };
    match op.as_str() {
        "+" if variable(a) => constant(b),
        "+" if variable(b) => constant(a),
        "-" if variable(a) => constant(b)?.checked_neg(),
        _ => None,
    }
}

fn formula(base: Abs, delta: i64, t: Abs, env: &Env<'_>, pos: Pos) -> Analysis<Abs> {
    let movement = t.arithmetic(Abs::constant(delta as i128), "*", env, pos)?;
    base.arithmetic(movement, "+", env, pos)
}

impl<'a, 'r> Checker<'a, 'r> {
    pub(super) fn induct(
        &mut self,
        test: &'a Expr,
        body: &'a [Stmt],
        pos: Pos,
        env: &mut Env<'a>,
    ) -> Analysis<()> {
        let unsupported = (pos, "unsupported_loop");
        let ExprKind::Binary(op, a, b) = &test.kind else {
            return Err(unsupported);
        };
        let ExprKind::Var(counter) = &a.kind else {
            return Err(unsupported);
        };
        let direction: i64 = match op.as_str() {
            "<" => 1,
            ">" => -1,
            _ => return Err(unsupported),
        };
        let index = slot(env, counter, pos)?;
        let start = env[index].1;
        if !start.exact() || env.len() + 1 >= SLOTS {
            return Err(unsupported);
        }
        let bound_slot = match &b.kind {
            ExprKind::Var(n) => Some(slot(env, n, pos)?),
            ExprKind::Lit(Value::I64(_)) => None,
            _ => return Err(unsupported),
        };
        let bound = self.eval(b, env)?;
        // Require entry on the correct side of the bound. This makes the
        // exact iteration count d nonnegative even when the loop is skipped.
        let distance = if direction > 0 {
            bound.arithmetic(start, "-", env, pos)?
        } else {
            start.arithmetic(bound, "-", env, pos)?
        };
        if distance.lo < 0 {
            return Err((pos, "loop_direction_not_implied"));
        }
        let mut writes = Vec::new();
        for stmt in body {
            self.step(stmt.pos)?;
            match &stmt.kind {
                StmtKind::Let(..) | StmtKind::Assert(..) => {}
                StmtKind::Assign(n, expr) => {
                    let i = slot(env, n, stmt.pos).map_err(|_| unsupported)?;
                    if i < self.offset + self.fun.params.len()
                        || Some(i) == bound_slot
                        || !env[i].1.exact()
                        || writes.iter().any(|&(j, _)| j == i)
                    {
                        return Err(unsupported);
                    }
                    let delta = change(n, expr).ok_or(unsupported)?;
                    writes.push((i, delta));
                }
                _ => return Err(unsupported),
            }
        }
        if !writes.contains(&(index, direction)) {
            return Err(unsupported);
        }

        // Before iteration t, each changed local is base + stride*t. For
        // t=0 this follows from the exact entry values. Check one symbolic
        // transfer for all 0 <= t < max(d), a superset of reachable t's.
        if distance.hi > 0 {
            let mut state = env.clone();
            let tick = Abs::parameter(state.len(), false)
                .clipped(0, distance.hi - 1)
                .ok_or(unsupported)?;
            state.push(("$iteration", tick));
            for &(i, stride) in &writes {
                state[i].1 = formula(env[i].1, stride, tick, &state, pos)?;
            }
            let next = self.block(body, vec![state])?;
            if next.len() != 1 {
                return Err(unsupported);
            }
            let step = tick.arithmetic(Abs::constant(1), "+", &next[0], pos)?;
            for &(i, stride) in &writes {
                let expected = formula(env[i].1, stride, step, &next[0], pos)?;
                if next[0][i].1.compare(expected, "==", &next[0], pos)? != Some(true) {
                    return Err((pos, "loop_invariant_not_inductive"));
                }
            }
        }

        // The unchanged bound and unit stride imply the exact guard
        // equivalence t < d. Rank d - t is positive and drops by one on
        // every taken iteration. Substitute t=d at exit for all modified slots.
        let mut formulas = Vec::new();
        for &(i, stride) in &writes {
            let (name, base) = env[i];
            formulas.push(format!(
                r#"{{"variable":{},"initial":{},"stride":{stride}}}"#,
                quoted(name),
                base.lo
            ));
            env[i].1 = if i == index {
                bound
            } else {
                formula(base, stride, distance, env, pos)?
            };
        }
        if self.report.loops.len() >= 32 {
            return Err((pos, "loop_limit"));
        }
        self.report.loops.push(format!(
            r#"{{"function":{},"line":{},"column":{},"counter":{},"iterations":[{},{}],"invariants":[{}],"rank":"iterations_remaining","entry":true,"step":{},"exit":true,"termination":true}}"#,
            quoted(self.frames.last().unwrap()), pos.line, pos.col, quoted(counter),
            distance.lo,distance.hi,formulas.join(","),
            if distance.hi > 0 { "true" } else { "null" },
        ));
        Ok(())
    }
}
