//! Type-checked, stack-based bytecode. No instruction can access the host.
use crate::model::*;
use std::collections::{BTreeMap, BTreeSet};
#[path = "bytecode_cache.rs"]
pub(crate) mod cache;
#[path = "jit.rs"]
pub mod jit;

const MAX_SLOTS: usize = 4096;
const MAX_FRAMES: usize = 128;
const MAX_NESTING: usize = 96;

#[derive(Clone, Debug)]
pub struct Code {
    pub deps: BTreeSet<String>,
    name: String,
    pos: Pos,
    sig: Sig,
    slots: usize,
    instructions: Vec<(Op, Pos)>,
}

impl Code {
    /// The static list includes checks on untaken branches. Re-read positions
    /// from instructions so comment-only source edits retain accurate locations.
    pub fn checks(&self) -> impl Iterator<Item = (&'static str, Pos)> + '_ {
        self.instructions.iter().filter_map(|(op, pos)| match op {
            Op::Check(id, _) => Some((*id, *pos)),
            _ => None,
        })
    }

    pub fn remap(&mut self, positions: &BTreeMap<(usize, usize), Pos>) {
        let update = |p: &mut Pos| {
            if let Some(new) = positions.get(&(p.line, p.col)) {
                *p = *new;
            }
        };
        update(&mut self.pos);
        for (_, pos) in &mut self.instructions {
            update(pos);
        }
    }
}

#[derive(Clone, Debug)]
enum Op {
    Const(Value),
    Load(usize),
    Store(usize),
    Neg,
    Not,
    Binary(Binary),
    Jump(usize),
    // A short-circuit branch retains its boolean only on the taken edge.
    Branch {
        when: bool,
        keep: bool,
        target: usize,
    },
    Check(&'static str, &'static str),
    Native(Native),
    Call(String, usize, Ty),
    Return,
}

#[derive(Clone, Copy, Debug)]
enum Binary {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// A closed instruction set. There is no symbol lookup or plugin loading.
#[derive(Clone, Copy, Debug)]
enum Native {
    Pack,
    Add,
    Lane,
    Pair,
    First,
    Second,
    Data(u32),
}

impl Native {
    fn resolve(name: &str) -> Option<Self> {
        match name {
            "native.f32x4" => Some(Self::Pack),
            "native.vector_add_f32" => Some(Self::Add),
            "native.lane" => Some(Self::Lane),
            "native.pair" => Some(Self::Pair),
            "native.first" => Some(Self::First),
            "native.second" => Some(Self::Second),
            _ => None,
        }
    }

    fn signature(self) -> (std::borrow::Cow<'static, [Ty]>, Ty) {
        use Ty::*;
        let (s, r): (&'static [Ty], Ty) = match self {
            Self::Data(id) => return crate::data::signature(id),
            Self::Pack => (&[I64; 4], F32x4),
            Self::Add => (&[F32x4, F32x4], F32x4),
            Self::Lane => (&[F32x4, I64], I64),
            Self::Pair => (&[I64, I64], Pair),
            Self::First | Self::Second => (&[Pair], I64),
        };
        (std::borrow::Cow::Borrowed(s), r)
    }

    fn execute(self, stack: &mut Vec<Value>, pos: Pos) -> DResult<()> {
        if let Self::Data(op) = self {
            return crate::data::execute(op, stack, pos);
        }
        use Value::{F32x4, Pair, I64};
        let start = stack
            .len()
            .checked_sub(self.signature().0.len())
            .ok_or_else(|| invalid(pos))?;
        let value = match (self, &stack[start..]) {
            (Self::Pair, &[I64(a), I64(b)]) => Pair(a, b),
            (Self::First, &[Pair(a, _)]) => I64(a),
            (Self::Second, &[Pair(_, b)]) => I64(b),
            (Self::Pack, &[I64(a), I64(b), I64(c), I64(d)]) => {
                // All I64 values fit in the finite range of F32. Precision may be lost.
                F32x4([a, b, c, d].map(|v| (v as f32).to_bits()))
            }
            (Self::Add, &[F32x4(a), F32x4(b)]) => {
                let mut out = [0; 4];
                for i in 0..4 {
                    let sum = f32::from_bits(a[i]) + f32::from_bits(b[i]);
                    if !sum.is_finite() {
                        return Err(Error::new(
                            "E_NONFINITE",
                            pos,
                            format!("non-finite sum in lane {i}"),
                        ));
                    }
                    out[i] = sum.to_bits();
                }
                F32x4(out)
            }
            (Self::Lane, &[F32x4(v), I64(i)]) => {
                if !(0..4).contains(&i) {
                    return Err(Error::new(
                        "E_BOUNDS",
                        pos,
                        format!("lane {i} is outside 0..4"),
                    ));
                }
                let n = f32::from_bits(v[i as usize]);
                // I64::MAX rounds up to 2^63 as F32. The upper bound must be exclusive.
                let lower = i64::MIN as f32;
                if !n.is_finite() || n.fract() != 0.0 || !(lower..-lower).contains(&n) {
                    return Err(Error::new(
                        "E_NUMERIC",
                        pos,
                        "lane is not an integer in the I64 range",
                    ));
                }
                I64(n as i64)
            }
            _ => return Err(invalid(pos)),
        };
        stack.truncate(start);
        stack.push(value);
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Binding {
    slot: usize,
    ty: Ty,
    mutable: bool,
}

struct Compiler<'a> {
    module: &'a str,
    signatures: &'a BTreeMap<String, Sig>,
    scopes: Vec<BTreeMap<String, Binding>>,
    code: Code,
    returns: Vec<usize>,
    // One list of pending exit jumps per enclosing loop.
    breaks: Vec<Vec<usize>>,
}

pub fn compile(module: &str, fun: &Function, signatures: &BTreeMap<String, Sig>) -> DResult<Code> {
    let name = format!("{module}.{}", fun.name);
    let mut compiler = Compiler {
        module,
        signatures,
        scopes: vec![BTreeMap::new()],
        code: Code {
            name: name.clone(),
            deps: BTreeSet::new(),
            pos: fun.pos,
            sig: fun.sig(),
            slots: 0,
            instructions: vec![],
        },
        returns: vec![],
        breaks: vec![],
    };
    compiler.function(fun).map_err(|e| e.at(name))?;
    Ok(compiler.code)
}

fn expect_type(pos: Pos, actual: Ty, expected: Ty) -> DResult<()> {
    if actual != expected {
        return Err(Error::new(
            "E_TYPE",
            pos,
            format!("expected {expected:?}, got {actual:?}"),
        ));
    }
    Ok(())
}

impl Compiler<'_> {
    fn emit(&mut self, op: Op, pos: Pos) -> usize {
        let index = self.code.instructions.len();
        self.code.instructions.push((op, pos));
        index
    }

    fn patch(&mut self, index: usize) {
        let pc = self.code.instructions.len();
        match &mut self.code.instructions[index].0 {
            Op::Jump(target) | Op::Branch { target, .. } => *target = pc,
            _ => unreachable!("only pending jumps are patched"),
        }
    }

    fn lookup(&self, name: &str) -> Option<Binding> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name))
            .copied()
    }

    fn resolve(&self, name: &str, pos: Pos) -> DResult<Binding> {
        self.lookup(name)
            .ok_or_else(|| Error::new("E_UNKNOWN_NAME", pos, format!("unknown binding '{name}'")))
    }

    fn declare(&mut self, name: &str, ty: Ty, mutable: bool, pos: Pos) -> DResult<usize> {
        if name == "result" || self.lookup(name).is_some() {
            return Err(Error::new(
                "E_DUPLICATE",
                pos,
                format!("reserved or duplicate binding '{name}'"),
            ));
        }
        let slot = self.code.slots;
        // Reserve the last slot for the return value visible to postconditions.
        if slot >= MAX_SLOTS - 1 {
            return Err(Error::new("E_LIMIT", pos, "too many local bindings"));
        }
        self.code.slots += 1;
        self.scopes
            .last_mut()
            .unwrap()
            .insert(name.into(), Binding { slot, ty, mutable });
        Ok(slot)
    }

    fn function(&mut self, fun: &Function) -> DResult<()> {
        for (name, ty) in &fun.params {
            self.declare(name, *ty, false, fun.pos)?;
        }
        for pre in &fun.requires {
            self.check(pre, "E_REQUIRES", "precondition failed")?;
        }
        if !self.block(&fun.body)? {
            return Err(Error::new(
                "E_MISSING_RETURN",
                fun.pos,
                "not all paths return a value",
            ));
        }
        // Each return leaves one value above the locals. At this shared epilogue
        // it acts as the read-only 'result' binding. Body locals are out of scope.
        for jump in std::mem::take(&mut self.returns) {
            self.patch(jump);
        }
        self.scopes[0].insert(
            "result".into(),
            Binding {
                slot: self.code.slots,
                ty: fun.ret,
                mutable: false,
            },
        );
        for post in &fun.ensures {
            self.check(post, "E_ENSURES", "postcondition failed")?;
        }
        self.emit(Op::Return, fun.pos);
        Ok(())
    }

    fn check(&mut self, expr: &Expr, code: &'static str, message: &'static str) -> DResult<()> {
        expect_type(expr.pos, self.expr(expr, 0)?, Ty::Bool)?;
        self.emit(Op::Check(code, message), expr.pos);
        Ok(())
    }

    /// A loop may execute zero times. Only a return or two returning arms of
    /// an if guarantee a return. Even unreachable code must pass all checks.
    fn block(&mut self, stmts: &[Stmt]) -> DResult<bool> {
        if self.scopes.len() > MAX_NESTING {
            return Err(Error::new(
                "E_LIMIT",
                self.code.pos,
                "statement nesting limit exceeded",
            ));
        }
        self.scopes.push(BTreeMap::new());
        let mut returns = false;
        for stmt in stmts {
            let pos = stmt.pos;
            match &stmt.kind {
                StmtKind::Let(name, mutable, expr) => {
                    let ty = self.expr(expr, 0)?;
                    let slot = self.declare(name, ty, *mutable, pos)?;
                    self.emit(Op::Store(slot), pos);
                }
                StmtKind::Assign(name, expr) => {
                    let binding = self.resolve(name, pos)?;
                    if !binding.mutable {
                        return Err(Error::new(
                            "E_IMMUTABLE",
                            pos,
                            format!("cannot reassign '{name}'"),
                        )
                        .hint("declare the binding with `let mut` (or `var`) to make it mutable"));
                    }
                    expect_type(expr.pos, self.expr(expr, 0)?, binding.ty)?;
                    self.emit(Op::Store(binding.slot), pos);
                }
                StmtKind::If(test, yes, no) => {
                    // A lowered match/for block has a private capture local.
                    // Emit only its body so every target has one stack height.
                    if matches!(test.kind, ExprKind::Lit(Value::Bool(true)))
                        && no.is_empty()
                        && matches!(yes.first().map(|s|&s.kind),Some(StmtKind::Let(n,_,_)) if n.starts_with('$'))
                    {
                        returns |= self.block(yes)?;
                        continue;
                    }
                    let otherwise = self.condition(test)?;
                    let a = self.block(yes)?;
                    let done = self.emit(Op::Jump(0), pos);
                    self.patch(otherwise);
                    let b = self.block(no)?;
                    self.patch(done);
                    returns |= a && b;
                }
                StmtKind::While(test, body) => {
                    let start = self.code.instructions.len();
                    let done = self.condition(test)?;
                    self.breaks.push(vec![done]);
                    self.block(body)?;
                    self.emit(Op::Jump(start), pos);
                    for exit in self.breaks.pop().unwrap() {
                        self.patch(exit);
                    }
                }
                StmtKind::Break => {
                    if self.breaks.is_empty() {
                        return Err(Error::new("E_BREAK", pos, "break outside a while loop"));
                    }
                    let exit = self.emit(Op::Jump(0), pos);
                    self.breaks.last_mut().unwrap().push(exit);
                }
                StmtKind::Assert(expr) => self.check(expr, "E_ASSERT", "assertion failed")?,
                StmtKind::Return(expr) => {
                    expect_type(expr.pos, self.expr(expr, 0)?, self.code.sig.ret)?;
                    let jump = self.emit(Op::Jump(0), pos);
                    self.returns.push(jump);
                    returns = true;
                }
            }
        }
        self.scopes.pop();
        Ok(returns)
    }

    fn condition(&mut self, test: &Expr) -> DResult<usize> {
        expect_type(test.pos, self.expr(test, 0)?, Ty::Bool)?;
        Ok(self.emit(
            Op::Branch {
                when: false,
                keep: false,
                target: 0,
            },
            test.pos,
        ))
    }

    fn expr(&mut self, expr: &Expr, depth: usize) -> DResult<Ty> {
        let pos = expr.pos;
        if depth >= MAX_NESTING {
            return Err(Error::new(
                "E_LIMIT",
                pos,
                "expression nesting limit exceeded",
            ));
        }
        match &expr.kind {
            ExprKind::Lit(value) => {
                self.emit(Op::Const(*value), pos);
                Ok(value.ty())
            }
            ExprKind::Var(name) => {
                let b = self.resolve(name, pos)?;
                self.emit(Op::Load(b.slot), pos);
                Ok(b.ty)
            }
            ExprKind::Call(name, args) => {
                if let Some(field) = name.strip_prefix("$field:") {
                    let recv = args.first().ok_or_else(|| invalid(pos))?;
                    let t = self.expr(recv, depth + 1)?;
                    let id = crate::data::field(t, field, pos)?;
                    let (params, ret) = crate::data::signature(id);
                    if params.len() != args.len() {
                        return Err(Error::new("E_ARITY", pos, "invalid field operation"));
                    }
                    for (a, t) in args.iter().skip(1).zip(params.iter().skip(1)) {
                        expect_type(a.pos, self.expr(a, depth + 1)?, *t)?;
                    }
                    self.emit(Op::Native(Native::Data(id)), pos);
                    return Ok(ret);
                }
                let full = if name.contains('.') {
                    name.clone()
                } else {
                    format!("{}.{name}", self.module)
                };
                let denied = || {
                    Error::new(
                        "E_UNAUTHORIZED_CALL",
                        pos,
                        format!("no permitted function '{full}'"),
                    )
                };
                let (params, ret, op) = if let Some(id) = crate::data::resolve(name, pos)? {
                    let (params, ret) = crate::data::signature(id);
                    (params, ret, Op::Native(Native::Data(id)))
                } else if full.starts_with("native.") {
                    let builtin = Native::resolve(&full).ok_or_else(denied)?;
                    let (params, ret) = builtin.signature();
                    (params, ret, Op::Native(builtin))
                } else if let Some(sig) = self.signatures.get(&full) {
                    self.code.deps.insert(full.clone());
                    (
                        std::borrow::Cow::Borrowed(sig.params.as_slice()),
                        sig.ret,
                        Op::Call(full.clone(), args.len(), sig.ret),
                    )
                } else if let Some((receiver, method)) = name
                    .split_once('.')
                    .filter(|(receiver, _)| self.lookup(receiver).is_some())
                {
                    // Method-call form on a local value: `value.method(args)`.
                    // A dotted name is first treated as a module function and
                    // only falls back here when no such function is visible.
                    let recv = Expr {
                        pos,
                        kind: ExprKind::Var(receiver.to_owned()),
                    };
                    let t = self.expr(&recv, depth + 1)?;
                    let id = crate::data::field(t, method, pos)?;
                    let (params, ret) = crate::data::signature(id);
                    if params.len() != args.len() + 1 {
                        return Err(Error::new(
                            "E_ARITY",
                            pos,
                            format!(
                                "'{method}' expects {} arguments, got {}",
                                params.len() - 1,
                                args.len()
                            ),
                        ));
                    }
                    for (arg, expected) in args.iter().zip(params.iter().skip(1)) {
                        expect_type(arg.pos, self.expr(arg, depth + 1)?, *expected)?;
                    }
                    self.emit(Op::Native(Native::Data(id)), pos);
                    return Ok(ret);
                } else {
                    return Err(denied());
                };
                if params.len() != args.len() {
                    return Err(Error::new(
                        "E_ARITY",
                        pos,
                        format!(
                            "'{full}' expects {} arguments, got {}",
                            params.len(),
                            args.len()
                        ),
                    ));
                }
                for (arg, expected) in args.iter().zip(params.iter()) {
                    expect_type(arg.pos, self.expr(arg, depth + 1)?, *expected)?;
                }
                self.emit(op, pos);
                Ok(ret)
            }
            ExprKind::Unary(op, arg) => {
                let (instr, ty) = match op.as_str() {
                    "-" => (Op::Neg, Ty::I64),
                    "!" => (Op::Not, Ty::Bool),
                    _ => return Err(Error::new("E_TYPE", pos, "unsupported unary operator")),
                };
                expect_type(arg.pos, self.expr(arg, depth + 1)?, ty)?;
                self.emit(instr, pos);
                Ok(ty)
            }
            ExprKind::Binary(op, left, right) => {
                let lhs = self.expr(left, depth + 1)?;
                if op == "&&" || op == "||" {
                    expect_type(left.pos, lhs, Ty::Bool)?;
                    let skip = self.emit(
                        Op::Branch {
                            when: op == "||",
                            keep: true,
                            target: 0,
                        },
                        pos,
                    );
                    expect_type(right.pos, self.expr(right, depth + 1)?, Ty::Bool)?;
                    self.patch(skip);
                    return Ok(Ty::Bool);
                }
                let rhs = self.expr(right, depth + 1)?;
                expect_type(right.pos, rhs, lhs)?;
                use Binary::*;
                let opcode = match op.as_str() {
                    "+" => Add,
                    "-" => Sub,
                    "*" => Mul,
                    "/" => Div,
                    "%" => Rem,
                    "==" => Eq,
                    "!=" => Ne,
                    "<" => Lt,
                    "<=" => Le,
                    ">" => Gt,
                    ">=" => Ge,
                    _ => return Err(Error::new("E_TYPE", pos, "unsupported binary operator")),
                };
                if !matches!(opcode, Eq | Ne) {
                    expect_type(left.pos, lhs, Ty::I64)?;
                }
                self.emit(Op::Binary(opcode), pos);
                Ok(if matches!(opcode, Add | Sub | Mul | Div | Rem) {
                    Ty::I64
                } else {
                    Ty::Bool
                })
            }
        }
    }
}

fn invalid(pos: Pos) -> Error {
    Error::new("E_BYTECODE", pos, "inconsistent bytecode or operand stack")
}

fn overflow(pos: Pos) -> Error {
    Error::new("E_OVERFLOW", pos, "I64 arithmetic overflow")
}

// A small return type keeps successful integer operations in registers.
// Both the stack interpreter and the local expression accumulator rely on
// these checked Rust operations. No JIT algebra or register state is shared.
enum IntegerStep {
    Int(i64),
    Bool(bool),
    Overflow,
    Zero,
}

#[inline(always)]
fn integer_step(op: Binary, a: i64, b: i64) -> IntegerStep {
    use Binary::*;
    use IntegerStep::*;
    let n = match op {
        Add => a.checked_add(b),
        Sub => a.checked_sub(b),
        Mul => a.checked_mul(b),
        Div | Rem if b == 0 => return Zero,
        Div => a.checked_div(b),
        Rem => a.checked_rem(b),
        Lt => return Bool(a < b),
        Le => return Bool(a <= b),
        Gt => return Bool(a > b),
        Ge => return Bool(a >= b),
        Eq => return Bool(a == b),
        Ne => return Bool(a != b),
    };
    n.map_or(Overflow, Int)
}

fn zero(pos: Pos) -> Error {
    Error::new("E_DIV_ZERO", pos, "division or remainder by zero")
}

fn binary(op: Binary, a: Value, b: Value, pos: Pos) -> DResult<Value> {
    use Binary::*;
    use Value::*;
    if let (I64(x), I64(y)) = (a, b) {
        return match integer_step(op, x, y) {
            IntegerStep::Int(i) => Ok(I64(i)),
            IntegerStep::Bool(b) => Ok(Bool(b)),
            IntegerStep::Overflow => Err(overflow(pos)),
            IntegerStep::Zero => Err(zero(pos)),
        };
    }
    if a.ty() != b.ty() || !matches!(op, Eq | Ne) {
        return Err(invalid(pos));
    }
    let equal = match (a, b) {
        (F32x4(x), F32x4(y)) => (0..4).all(|i| f32::from_bits(x[i]) == f32::from_bits(y[i])),
        _ => a == b,
    };
    Ok(Bool(if matches!(op, Eq) { equal } else { !equal }))
}

/// A frame owns a suffix of the shared value stack: arguments, remaining
/// local slots, then operands. Calls reuse the caller's arguments in place.
struct Frame<'a> {
    code: &'a Code,
    pc: usize,
    base: usize,
}

fn frame<'a>(code: &'a Code, stack: &mut Vec<Value>, argc: usize, pos: Pos) -> DResult<Frame<'a>> {
    if argc != code.sig.params.len() {
        return Err(Error::new(
            "E_ARITY",
            pos,
            format!(
                "'{}' expects {} arguments, got {argc}",
                code.name,
                code.sig.params.len()
            ),
        ));
    }
    let base = stack.len().checked_sub(argc).ok_or_else(|| invalid(pos))?;
    for (arg, ty) in stack[base..].iter().zip(&code.sig.params) {
        expect_type(pos, arg.ty(), *ty)?;
    }
    // Declaration always emits Store before the binding is visible.
    stack.resize(base + code.slots, Value::Bool(false));
    Ok(Frame { code, pc: 0, base })
}

pub fn run<C: std::borrow::Borrow<Code>>(
    program: &BTreeMap<String, C>,
    name: &str,
    args: Vec<Value>,
    fuel: &mut u64,
) -> DResult<Value> {
    interpret::<true, C>(program, name, args, fuel)
}

fn interpret<const FUSE: bool, C: std::borrow::Borrow<Code>>(
    program: &BTreeMap<String, C>,
    name: &str,
    args: Vec<Value>,
    fuel: &mut u64,
) -> DResult<Value> {
    let entry = program
        .get(name)
        .map(|v| v.borrow())
        .filter(|code| code.name == name)
        .ok_or_else(|| {
            Error::new(
                "E_UNAUTHORIZED_CALL",
                Pos::default(),
                "entry function unavailable",
            )
            .at(name)
        })?;
    let argc = args.len();
    let mut stack = args;
    let mut current = frame(entry, &mut stack, argc, entry.pos).map_err(|e| e.at(name))?;
    let mut callers = Vec::new();
    // A program is immutable for this run. Never carry a function address
    // or a map hit across runs, which may have a different active revision.
    let mut previous: Option<&Code> = None;
    // This loop never recurses through the Rust call stack. Every instruction,
    // including branches, calls and contract checks, spends from the same budget.
    loop {
        let code = current.code;
        let Some((op, pos)) = code.instructions.get(current.pc) else {
            return Err(invalid(code.pos).at(&code.name));
        };
        let pos = *pos;
        if *fuel == 0 {
            return Err(Error::new("E_FUEL", pos, "instruction budget exhausted").at(&code.name));
        }
        *fuel -= 1;
        current.pc += 1;
        let bad = || invalid(pos).at(&code.name);
        match op {
            // Read integer expressions into a local accumulator. Only fuse
            // two adjacent instructions if both are funded, with no jump,
            // call, check or unmaterialized result binding between them.
            Op::Const(_) | Op::Load(_) if FUSE => {
                let v = match op {
                    Op::Const(v) => *v,
                    Op::Load(slot) => *stack.get(current.base + slot).ok_or_else(bad)?,
                    _ => unreachable!(),
                };
                let Value::I64(mut acc) = v else {
                    stack.push(v);
                    continue;
                };
                loop {
                    if *fuel >= 2 {
                        if let [(rhs, _), (Op::Binary(b), p), ..] = &code.instructions[current.pc..]
                        {
                            let value = match rhs {
                                Op::Const(v) => Some(v),
                                Op::Load(slot) if *slot < code.slots => {
                                    stack.get(current.base + slot)
                                }
                                _ => None,
                            };
                            if let Some(Value::I64(rhs)) = value {
                                *fuel -= 2;
                                current.pc += 2;
                                match integer_step(*b, acc, *rhs) {
                                    IntegerStep::Int(i) => {
                                        acc = i;
                                        continue;
                                    }
                                    IntegerStep::Bool(b) => {
                                        // Consume a funded branch immediately. At a budget
                                        // boundary leave the result for the ordinary path.
                                        if *fuel > 0 {
                                            if let Some((Op::Branch { when, keep, target }, _)) =
                                                code.instructions.get(current.pc)
                                            {
                                                *fuel -= 1;
                                                current.pc += 1;
                                                if b == *when {
                                                    if *keep {
                                                        stack.push(Value::Bool(b));
                                                    }
                                                    current.pc = *target;
                                                }
                                                break;
                                            }
                                        }
                                        stack.push(Value::Bool(b));
                                        break;
                                    }
                                    IntegerStep::Overflow => {
                                        return Err(overflow(*p).at(&code.name))
                                    }
                                    IntegerStep::Zero => return Err(zero(*p).at(&code.name)),
                                }
                            }
                        }
                    }
                    if *fuel > 0 {
                        if let Some((Op::Store(slot), p)) = code.instructions.get(current.pc) {
                            *fuel -= 1;
                            current.pc += 1;
                            *stack
                                .get_mut(current.base + slot)
                                .ok_or_else(|| invalid(*p).at(&code.name))? = Value::I64(acc);
                            break;
                        }
                    }
                    stack.push(Value::I64(acc));
                    break;
                }
            }
            Op::Const(value) => stack.push(*value),
            Op::Load(slot) => {
                let value = *stack.get(current.base + slot).ok_or_else(bad)?;
                stack.push(value);
            }
            Op::Store(slot) => {
                let value = stack.pop().ok_or_else(bad)?;
                *stack.get_mut(current.base + slot).ok_or_else(bad)? = value;
            }
            Op::Neg => {
                let Some(Value::I64(v)) = stack.pop() else {
                    return Err(bad());
                };
                let result = v
                    .checked_neg()
                    .ok_or_else(|| overflow(pos).at(&code.name))?;
                stack.push(Value::I64(result));
            }
            Op::Not => {
                let Some(Value::Bool(v)) = stack.pop() else {
                    return Err(bad());
                };
                stack.push(Value::Bool(!v));
            }
            Op::Binary(op) => {
                let b = stack.pop().ok_or_else(bad)?;
                let a = stack.pop().ok_or_else(bad)?;
                stack.push(binary(*op, a, b, pos).map_err(|e| e.at(&code.name))?);
            }
            Op::Jump(target) => current.pc = *target,
            Op::Branch { when, keep, target } => {
                let Some(Value::Bool(test)) = stack.pop() else {
                    return Err(bad());
                };
                if test == *when {
                    if *keep {
                        stack.push(Value::Bool(test));
                    }
                    current.pc = *target;
                }
            }
            Op::Check(id, message) => {
                let Some(Value::Bool(ok)) = stack.pop() else {
                    return Err(bad());
                };
                if !ok {
                    // Only the failing frame's immutable parameters are relevant.
                    // In the shared return epilogue the actual return value lies
                    // immediately above the frame's local slots.
                    let args = stack
                        .get(current.base..current.base + code.sig.params.len())
                        .ok_or_else(bad)?;
                    let result = if *id == "E_ENSURES" {
                        Some(*stack.get(current.base + code.slots).ok_or_else(bad)?)
                    } else {
                        None
                    };
                    return Err(Error::new(id, pos, *message)
                        .at(&code.name)
                        .with_witness(args.to_vec(), result));
                }
                crate::coverage::hit(&code.name, *id, pos);
            }
            Op::Native(native) => native
                .execute(&mut stack, pos)
                .map_err(|e| e.at(&code.name))?,
            Op::Call(target, argc, ret) => {
                if callers.len() + 1 >= MAX_FRAMES {
                    return Err(
                        Error::new("E_CALL_DEPTH", pos, "call depth exceeds 128").at(&code.name)
                    );
                }
                let callee = previous
                    .filter(|f| FUSE && f.name == *target)
                    .or_else(|| {
                        program
                            .get(target)
                            .map(|v| v.borrow())
                            .filter(|c| c.name == *target)
                    })
                    .ok_or_else(|| {
                        Error::new(
                            "E_UNAUTHORIZED_CALL",
                            pos,
                            format!("function '{target}' unavailable"),
                        )
                        .at(&code.name)
                    })?;
                previous = Some(callee);
                expect_type(pos, callee.sig.ret, *ret).map_err(|e| e.at(&code.name))?;
                let next = frame(callee, &mut stack, *argc, pos).map_err(|e| e.at(&code.name))?;
                callers.push(current);
                current = next;
            }
            Op::Return => {
                let value = stack.pop().ok_or_else(bad)?;
                if value.ty() != code.sig.ret || stack.len() != current.base + code.slots {
                    return Err(bad());
                }
                let Some(caller) = callers.pop() else {
                    return Ok(value);
                };
                stack.truncate(current.base);
                stack.push(value);
                current = caller;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse;
    use Value::{Bool, I64};

    fn build(sources: &[&str]) -> DResult<BTreeMap<String, Code>> {
        let modules = sources
            .iter()
            .map(|src| parse(src))
            .collect::<DResult<Vec<_>>>()?;
        let mut sigs = BTreeMap::new();
        for m in &modules {
            for f in &m.functions {
                sigs.insert(format!("{}.{}", m.name, f.name), f.sig());
            }
        }
        let mut out = BTreeMap::new();
        for m in modules {
            for f in m.functions {
                let code = compile(&m.name, &f, &sigs)?;
                out.insert(code.name.clone(), code);
            }
        }
        Ok(out)
    }

    fn eval(src: &str) -> DResult<Value> {
        run(&build(&[src])?, "m.main", vec![], &mut 10000)
    }

    #[test]
    fn break_targets_the_innermost_loop_and_still_checks_unreachable_code() {
        let src = "module m;
            fn main()->Pair {
                var i = 0; var n = 0;
                while true {
                    i = i + 1;
                    var j = 0;
                    while j < 20 {
                        j = j + 1;
                        if j == 1 { n = n + 1; }
                        else if j == 2 { break; }
                        else { return native.pair(0,0); }
                    }
                    if i == 3 { break; }
                    n = n + 10;
                }
                return native.pair(i,n);
            }";
        assert_eq!(eval(src), Ok(Value::Pair(3, 23)));
        for (body, code) in [
            ("break; return 0;", "E_BREAK"),
            ("return 1; break;", "E_BREAK"),
            ("while true { break; return 1; }", "E_MISSING_RETURN"),
            ("while true { break; return false; } return 0;", "E_TYPE"),
        ] {
            let src = format!("module m;fn main()->I64 {{ {body} }}");
            assert_eq!(eval(&src).unwrap_err().code, code);
        }
        let legacy =
            "module m;fn main()->I64 {var break=10;let Pair=5;break=break+Pair;return break;}";
        assert_eq!(eval(legacy), Ok(I64(15)));
    }

    #[test]
    fn pair_values_are_exact_and_never_coerced() {
        let src = "module m;
            fn flip(p:Pair)->Pair { return native.pair(native.second(p), native.first(p)); }
            fn main()->Pair {
                let x=native.pair(-9223372036854775808,9223372036854775807);
                assert x != native.pair(-9223372036854775808,9223372036854775806);
                assert x == flip(flip(x));
                return flip(x);
            }";
        assert_eq!(eval(src), Ok(Value::Pair(i64::MAX, i64::MIN)));
        for (expr, code) in [
            ("native.first(0)", "E_TYPE"),
            ("native.second(native.f32x4(1,2,3,4))", "E_TYPE"),
            ("native.pair(0,false)", "E_TYPE"),
            ("native.pair(0)", "E_ARITY"),
            ("native.pair(1,2) < native.pair(3,4)", "E_TYPE"),
            ("native.pair(1,2) == native.f32x4(1,2,3,4)", "E_TYPE"),
        ] {
            let src = format!("module m;fn main()->I64 {{ let x={expr}; return 0; }}");
            assert_eq!(eval(&src).unwrap_err().code, code);
        }
    }

    #[test]
    fn loop_locals_nested_calls_and_postconditions() {
        let program = build(&[
            "module m;
             fn twice(n: I64) -> I64 { return n + n; }
             fn sum(n: I64) -> I64 requires guard.ok(n); ensures guard.ok(result);
             {
                 if n == 0 { return 0; }
                 var i = n;
                 var s = 0;
                 while i > 0 { let x = twice(i); s = s + x; i = i - 1; }
                 return s;
             }
             fn main() -> I64 { return sum(0) + sum(twice(3)) + sum(2); }",
            "module guard; fn ok(n: I64) -> Bool { return n >= 0; }",
        ])
        .unwrap();
        assert_eq!(
            program["m.sum"].deps,
            BTreeSet::from(["guard.ok".into(), "m.twice".into()])
        );
        assert_eq!(run(&program, "m.main", vec![], &mut 1000), Ok(I64(48)));
        let err = run(&program, "m.sum", vec![I64(-2)], &mut 100).unwrap_err();
        assert_eq!(err.code, "E_REQUIRES");
        assert_eq!(err.context, "m.sum");
        assert_eq!(
            run(&program, "m.sum", vec![Bool(true)], &mut 100)
                .unwrap_err()
                .code,
            "E_TYPE"
        );
        assert_eq!(
            run(&program, "m.sum", vec![], &mut 100).unwrap_err().code,
            "E_ARITY"
        );
    }

    #[test]
    fn all_exits_check_contracts_without_body_locals() {
        let p = build(&["module m;
            fn sign(x: I64) -> I64 ensures result > 0;
            { if x < 0 { return -1; } else { return x; } }"])
        .unwrap();
        for n in [-2, 0] {
            let e = run(&p, "m.sign", vec![I64(n)], &mut 100).unwrap_err();
            assert_eq!(e.code, "E_ENSURES");
        }
        assert_eq!(run(&p, "m.sign", vec![I64(3)], &mut 100), Ok(I64(3)));
        let e = eval("module m; fn main() -> I64 ensures result == x; { let x = 1; return x; }");
        assert_eq!(e.unwrap_err().code, "E_UNKNOWN_NAME");
    }

    #[test]
    fn short_circuit_skips_evaluation_but_never_type_or_permission_checks() {
        let src = "module m; fn main() -> Bool {
            assert !(false && 1 / 0 == 0);
            assert true || 3 % 0 != 4;
            return (false || true) && (!false == true);
        }";
        assert_eq!(eval(src), Ok(Bool(true)));
        for (expr, code) in [
            ("true || host.read()", "E_UNAUTHORIZED_CALL"),
            ("false && 9", "E_TYPE"),
            ("true && 1 / 0 == 0", "E_DIV_ZERO"),
        ] {
            let src = format!("module m; fn main() -> Bool {{ return {expr}; }}");
            assert_eq!(eval(&src).unwrap_err().code, code);
        }
    }

    #[test]
    fn arithmetic_never_wraps_and_reports_operator_position() {
        for expr in [
            "9223372036854775807 + 1",
            "-9223372036854775808 - 1",
            "9223372036854775807 * 2",
            "-9223372036854775808 / -1",
            "-9223372036854775808 % -1",
            "-(-9223372036854775808)",
        ] {
            let src = format!("module m; fn main() -> I64 {{ return {expr}; }}");
            assert_eq!(eval(&src).unwrap_err().code, "E_OVERFLOW");
        }
        let mut p = build(&["module m; fn main() -> I64 {\nreturn 4 % 0; }"]).unwrap();
        let new = Pos { line: 11, col: 8 };
        p.get_mut("m.main")
            .unwrap()
            .remap(&BTreeMap::from([((2, 10), new)]));
        let err = run(&p, "m.main", vec![], &mut 100).unwrap_err();
        assert_eq!(err.code, "E_DIV_ZERO");
        assert_eq!(err.pos, new);
    }

    #[test]
    fn arithmetic_matches_wider_integer_oracle() {
        // A whole signed I64 product fits in I128. Evaluate there first,
        // narrowing only the final result, independently of checked_* in the VM.
        let mut seed = 17u64;
        let mut sample = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            seed as i64
        };
        for op in ["+", "-", "*", "/", "%", "==", "!=", "<=", ">=", "<", ">"] {
            let ty = if matches!(op, "+" | "-" | "*" | "/" | "%") {
                "I64"
            } else {
                "Bool"
            };
            let src = format!("module m; fn f(a: I64, b: I64) -> {ty} {{ return a {op} b; }}");
            let program = build(&[&src]).unwrap();
            for i in 0..1000 {
                let (a, b) = match i {
                    0 => (i64::MIN, -1),
                    1 => (0, 0),
                    2..=499 => (sample(), sample()),
                    _ => (sample() % 4096, sample() % 4096),
                };
                let actual =
                    run(&program, "m.f", vec![I64(a), I64(b)], &mut 32).map_err(|e| e.code);
                let (x, y) = (a as i128, b as i128);
                let narrow = |v| i64::try_from(v).map(I64).map_err(|_| "E_OVERFLOW");
                let expected = match op {
                    "+" => narrow(x + y),
                    "-" => narrow(x - y),
                    "*" => narrow(x * y),
                    "/" | "%" if y == 0 => Err("E_DIV_ZERO"),
                    "/" => narrow(x / y),
                    "%" => narrow(x / y).map(|_| I64((x % y) as i64)),
                    "==" => Ok(Bool(x == y)),
                    "!=" => Ok(Bool(x != y)),
                    "<=" => Ok(Bool(x <= y)),
                    ">=" => Ok(Bool(x >= y)),
                    "<" => Ok(Bool(x < y)),
                    ">" => Ok(Bool(x > y)),
                    _ => unreachable!(),
                };
                assert_eq!(actual, expected, "{a} {op} {b}");
            }
        }
    }

    #[test]
    fn rejects_bad_scopes_assignments_and_control_flow() {
        for (body, expected) in [
            ("let x = 1; x = 2; return x;", "E_IMMUTABLE"),
            ("var x = 1; x = false; return x;", "E_TYPE"),
            ("var x = 1; if true { let x = 2; } return x;", "E_DUPLICATE"),
            ("if true { let x = 2; } return x;", "E_UNKNOWN_NAME"),
            ("if false { return 2; }", "E_MISSING_RETURN"),
            ("return 2; return net.send();", "E_UNAUTHORIZED_CALL"),
            ("assert false; return 2;", "E_ASSERT"),
            ("return result;", "E_UNKNOWN_NAME"),
        ] {
            let src = format!("module m; fn main() -> I64 {{ {body} }}");
            assert_eq!(eval(&src).unwrap_err().code, expected, "{body}");
        }
    }

    #[test]
    fn loops_and_recursive_calls_share_finite_limits() {
        let src = "module m; fn main() -> I64 { while true {} return 1; }";
        let mut fuel = 100;
        let err = run(&build(&[src]).unwrap(), "m.main", vec![], &mut fuel).unwrap_err();
        assert_eq!((err.code, fuel), ("E_FUEL", 0));
        let p = build(&["module m; fn main() -> I64 { return main(); }"]).unwrap();
        for (budget, expected) in [(15, "E_FUEL"), (500, "E_CALL_DEPTH")] {
            let mut fuel = budget;
            assert_eq!(
                run(&p, "m.main", vec![], &mut fuel).unwrap_err().code,
                expected
            );
        }
    }

    #[test]
    fn native_vectors_are_typed_closed_and_do_not_add_external_dependencies() {
        let src = "module m;
            fn make() -> F32x4 {
                let a = native.f32x4(1, 2, -3, 4);
                let b = native.f32x4(-4, 8, 12, -3);
                let c = native.vector_add_f32(a, b);
                assert c == native.f32x4(-3, 10, 9, 1);
                return c;
            }
            fn main() -> I64 { return native.lane(make(), 2); }";
        let p = build(&[src]).unwrap();
        assert!(p["m.make"].deps.is_empty());
        assert_eq!(run(&p, "m.main", vec![], &mut 100), Ok(I64(9)));
        for (expr, expected) in [
            ("native.lane(v, -1)", "E_BOUNDS"),
            ("native.lane(v, 4)", "E_BOUNDS"),
            ("native.lane(v, 1)", "E_NUMERIC"),
            ("native.lane(v, true)", "E_TYPE"),
            ("native.lane(v)", "E_ARITY"),
            ("native.lane(v + v, 0)", "E_TYPE"),
            ("native.vector_add_f32(v, 1)", "E_TYPE"),
            ("native.other(v)", "E_UNAUTHORIZED_CALL"),
        ] {
            let src = format!(
                "module m; fn main() -> I64 {{
                let v = native.f32x4(0, 9223372036854775807, 0, 0);
                return {expr}; }}"
            );
            assert_eq!(eval(&src).unwrap_err().code, expected, "{expr}");
        }
    }

    #[test]
    fn native_conversions_check_range_and_nonfinite_results() {
        let src = "module m; fn main() -> I64 {
            let v = native.f32x4(-9223372036854775808, 16777217, 0, 0);
            assert native.lane(v, 1) == 16777216;
            return native.lane(v, 0);
        }";
        assert_eq!(eval(src), Ok(I64(i64::MIN)));
        for bad in [0.5f32, f32::INFINITY, f32::NAN] {
            let mut operands = vec![Value::F32x4([bad.to_bits(); 4]), I64(1)];
            let err = Native::Lane
                .execute(&mut operands, Pos::default())
                .unwrap_err();
            assert_eq!(err.code, "E_NUMERIC");
        }
        let src = "module m; fn main() -> F32x4 {
            var v = native.f32x4(0, 0, 0, 1);
            var i = 0;
            while i < 128 { v = native.vector_add_f32(v, v); i = i + 1; }
            return v;
        }";
        assert_eq!(eval(src).unwrap_err().code, "E_NONFINITE");
    }
}
