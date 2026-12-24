//! A lazy link pass for small scalar loops. It sees the live image at entry,
//! so replacing or rolling back a leaf cannot leave stale machine code active.
//! The checked bytecode itself is unchanged and remains the VM's input.
use super::*;
use dynasmrt::DynamicLabel;

const FRAME_LIMIT: usize = 256;
const CODE_LIMIT: usize = 512;
const INLINE_LIMIT: usize = 16;

pub(super) struct Linked {
    pub(super) code: ExecutableBuffer,
    slots: usize,
    sites: Vec<Site>,
}
struct Site {
    // A region of logical PCs for this exact call site. Positions are looked
    // up on failure in the current IR, including after a comment-only edit.
    call_pc: usize,
    pc_base: usize,
    token: Rc<()>,
}

fn scalar(f: &Code, slots: usize) -> bool {
    slots <= FRAME_LIMIT
        && f.instructions.len() <= CODE_LIMIT
        && matches!(f.sig.ret, Ty::I64 | Ty::Bool)
        && f.sig.params.iter().all(|t| matches!(t, Ty::I64 | Ty::Bool))
        && f.instructions.iter().all(|(op, _)| match op {
            Op::Native(_) => false,
            Op::Const(v) => matches!(v, Value::I64(_) | Value::Bool(_)),
            Op::Call(_, _, ty) => matches!(ty, Ty::I64 | Ty::Bool),
            _ => true,
        })
}

pub(super) fn candidate(f: &Code, slots: usize) -> bool {
    scalar(f, slots)
        && f.instructions
            .iter()
            .enumerate()
            .any(|(pc, (op, _))| matches!(op, Op::Jump(t) | Op::Branch {target:t,..} if *t <= pc))
}

type Func<'a> = (&'a Code, &'a Compiled);
fn callee<'a>(img: &Image<'a>, parent: &Code, pc: usize) -> Option<Func<'a>> {
    let Op::Call(name, argc, ret) = &parent.instructions.get(pc)?.0 else {
        return None;
    };
    let &(f, c) = img.get(name)?;
    if f.sig.params.len() == *argc && f.sig.ret == *ret {
        Some((f, c))
    } else {
        None
    }
}

impl Linked {
    fn valid(&self, img: &Image, parent: &Code) -> bool {
        self.sites.iter().all(|s| {
            callee(img, parent, s.call_pc).is_some_and(|(_, c)| Rc::ptr_eq(&c.token, &s.token))
        })
    }
}

pub(super) fn try_run(
    img: &Image,
    ir: &Code,
    native: &Compiled,
    args: &[u128],
    fuel: &mut u64,
) -> Option<DResult<u128>> {
    let mut cache = native.linked.borrow_mut();
    if !cache.as_ref().is_some_and(|c| c.valid(img, ir)) {
        *cache = link(img, ir, native);
    }
    let linked = cache.as_ref()?;
    let mut words = vec![0u128; linked.slots];
    words[..args.len()].copy_from_slice(args);
    let tag = execute(&linked.code, AssemblyOffset(0), &mut words, fuel);
    if tag == 0 {
        return Some(Ok(words[ir.slots]));
    }
    Some(Err(failure(img, ir, native, linked, &words, tag)))
}

fn failure(
    img: &Image,
    ir: &Code,
    native: &Compiled,
    linked: &Linked,
    words: &[u128],
    tag: u32,
) -> Error {
    let index = (tag >> 8) as usize;
    let (f, pc, frame) = if index < ir.instructions.len() {
        (ir, index, 0)
    } else {
        let Some(site) = linked.sites.iter().rev().find(|s| s.pc_base <= index) else {
            return invalid(ir.pos);
        };
        let Some((f, _)) = callee(img, ir, site.call_pc) else {
            return invalid(ir.pos);
        };
        (f, index - site.pc_base, native.slots)
    };
    let Some((op, pos)) = f.instructions.get(pc) else {
        return invalid(ir.pos);
    };
    let err = match (tag & 255, op) {
        (3, _) => Error::new("E_FUEL", *pos, "instruction budget exhausted"),
        (4, _) => overflow(*pos),
        (5, _) => Error::new("E_DIV_ZERO", *pos, "division or remainder by zero"),
        (6, Op::Check(id, msg)) => {
            let args = f
                .sig
                .params
                .iter()
                .enumerate()
                .map(|(i, &ty)| unpack(words[frame + i], ty))
                .collect();
            let returned = (*id == "E_ENSURES").then(|| unpack(words[frame + f.slots], f.sig.ret));
            Error::new(id, *pos, *msg).with_witness(args, returned)
        }
        _ => invalid(*pos),
    };
    err.at(&f.name)
}

fn link(img: &Image, f: &Code, c: &Compiled) -> Option<Linked> {
    // Layout of every reachable block was checked at compile() time. Keep
    // caller and callee frames disjoint and only inline one level. All leaves
    // share the trailing region because they cannot call one another.
    let mut size = f.instructions.len();
    let mut leaf_slots = 0;
    let mut sites = Vec::new();
    for (pc, (op, _)) in f.instructions.iter().enumerate() {
        if !matches!(op, Op::Call(..)) || c.depths[pc].is_none() {
            continue;
        }
        let (leaf, machine) = callee(img, f, pc)?;
        if sites.len() >= INLINE_LIMIT
            || size + leaf.instructions.len() > CODE_LIMIT
            || !scalar(leaf, machine.slots)
            || leaf
                .instructions
                .iter()
                .any(|(op, _)| matches!(op, Op::Call(..)))
        {
            return None;
        }
        leaf_slots = leaf_slots.max(machine.slots);
        sites.push(Site {
            call_pc: pc,
            pc_base: size,
            token: machine.token.clone(),
        });
        size += leaf.instructions.len();
    }
    let mut a = Assembler::new().ok()?;
    dynasm!(a; .arch x64; mov r9,[r8]);
    emit(&mut a, img, (f, c), 0, 0, None, &sites)?;
    // R10d always names the instruction *after* the current billing span.
    // On underflow R9 is the negative count of unfunded instructions, so
    // following that offset back yields the VM's precise first missing PC.
    dynasm!(a
        ; ->fuel: ; shl r9d,8; add r10d,r9d; xor r9d,r9d; lea eax,[r10+3]; jmp ->done
        ; ->overflow: ; lea eax,[r10-252]; jmp ->done
        ; ->zero: ; lea eax,[r10-251]; jmp ->done
        ; ->check: ; lea eax,[r10-250]
        ; ->done: ; mov [r8],r9; ret);
    Some(Linked {
        code: a.finalize().ok()?,
        slots: c.slots + leaf_slots,
        sites,
    })
}

// An SSA-like value within one straight-line segment. RAX may hold only
// one pending value. Materialize the stack before all control-flow joins.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Acc,
    Imm(i64),
    Mem(i32),
}
use Place::*;
fn offset(slot: usize) -> i32 {
    (16 * slot) as i32
}

fn save(a: &mut Assembler, v: Place, dst: i32) {
    match v {
        Acc => dynasm!(a;mov [rcx+dst],rax),
        Imm(val) if i32::try_from(val).is_ok() => dynasm!(a;mov QWORD [rcx+dst],val as i32),
        Imm(val) => dynasm!(a;mov r11,QWORD val;mov [rcx+dst],r11),
        Mem(src) if src == dst => (),
        Mem(src) => dynasm!(a;mov r11,[rcx+src];mov [rcx+dst],r11),
    }
}

fn load(a: &mut Assembler, v: Place) {
    match v {
        Acc => (),
        Imm(val) => dynasm!(a;mov rax,QWORD val),
        Mem(src) => dynasm!(a;mov rax,[rcx+src]),
    }
}
fn materialize(a: &mut Assembler, stack: &mut [Place], base: usize) {
    for (i, v) in stack.iter_mut().enumerate() {
        let dst = offset(base + i);
        save(a, *v, dst);
        *v = Mem(dst);
    }
}
fn spill(a: &mut Assembler, stack: &mut [Place], base: usize) {
    if let Some(i) = stack.iter().position(|v| *v == Acc) {
        let dst = offset(base + i);
        save(a, Acc, dst);
        stack[i] = Mem(dst);
    }
}

// Bill straight-line spans once. An arithmetic trap takes its own exit,
// charging just the prefix through the trapping instruction. If fuel ran
// out first, the existing underflow logic identifies that earlier PC.
fn charge(a: &mut Assembler, through: usize, amount: &mut i32) {
    if *amount > 0 {
        let tag = (through << 8) as i32;
        let n = *amount;
        dynasm!(a;mov r10d,tag;sub r9,n;jb ->fuel);
        *amount = 0;
    }
}

fn emit(
    a: &mut Assembler,
    img: &Image,
    (f, c): Func,
    frame: usize,
    pc_base: usize,
    exit: Option<(DynamicLabel, i32)>,
    sites: &[Site],
) -> Option<()> {
    let count = f.instructions.len();
    let labels: Vec<_> = (0..count).map(|_| a.new_dynamic_label()).collect();
    let mut join = vec![false; count];
    for (pc, (op, _)) in f.instructions.iter().enumerate() {
        if c.depths[pc].is_some() {
            if let Op::Jump(t) | Op::Branch { target: t, .. } = op {
                join[*t] = true;
            }
        }
    }
    let base = frame + f.slots;
    let mut stack = Vec::new();
    let mut pending = 0;
    let mut traps = Vec::new();
    let mut fused = None;
    for (pc, (op, _)) in f.instructions.iter().enumerate() {
        let Some(h) = c.depths[pc] else { continue };
        if fused == Some(pc) {
            continue;
        }
        let logical = pc_base + pc;
        if join[pc] {
            charge(a, logical, &mut pending);
            materialize(a, &mut stack, base);
            stack = (0..h).map(|i| Mem(offset(base + i))).collect();
        }
        if stack.len() != h {
            return None;
        }
        let here = labels[pc];
        dynasm!(a; =>here);
        pending += 1;
        match op {
            Op::Const(v) => stack.push(Imm(pack(*v) as i64)),
            Op::Load(slot) => {
                if *slot == f.slots {
                    materialize(a, &mut stack, base);
                }
                stack.push(Mem(offset(frame + slot)));
            }
            Op::Store(slot) => {
                let v = stack.pop()?;
                materialize(a, &mut stack, base);
                save(a, v, offset(frame + slot));
            }
            Op::Neg | Op::Not => {
                let v = stack.pop()?;
                spill(a, &mut stack, base);
                load(a, v);
                if matches!(op, Op::Neg) {
                    let trap = a.new_dynamic_label();
                    traps.push((trap, logical + 1, pending));
                    dynasm!(a;neg rax;jo =>trap);
                } else {
                    dynasm!(a;xor rax,1);
                }
                stack.push(Acc);
            }
            Op::Binary(b) => {
                let right = stack.pop()?;
                let left = stack.pop()?;
                spill(a, &mut stack, base);
                use Binary::*;
                // A consumed comparison need not become a boolean in memory.
                // Do not fuse across an incoming edge or a short-circuit join.
                if stack.is_empty()
                    && matches!(b, Eq | Ne | Lt | Le | Gt | Ge)
                    && !join.get(pc + 1).copied().unwrap_or(true)
                {
                    if let Some((
                        Op::Branch {
                            when,
                            target,
                            keep: false,
                        },
                        _,
                    )) = f.instructions.get(pc + 1)
                    {
                        pending += 1;
                        charge(a, logical + 2, &mut pending);
                        operands(a, left, right);
                        let dest = labels[*target];
                        dynasm!(a;cmp rax,r11);
                        match (*b, *when) {
                            (Eq, true) | (Ne, false) => dynasm!(a;je =>dest),
                            (Ne, true) | (Eq, false) => dynasm!(a;jne =>dest),
                            (Lt, true) | (Ge, false) => dynasm!(a;jl =>dest),
                            (Ge, true) | (Lt, false) => dynasm!(a;jge =>dest),
                            (Gt, true) | (Le, false) => dynasm!(a;jg =>dest),
                            (Le, true) | (Gt, false) => dynasm!(a;jle =>dest),
                            _ => return None,
                        }
                        fused = Some(pc + 1);
                        continue;
                    }
                }
                let trap = if matches!(b, Add | Sub | Mul) {
                    let trap = a.new_dynamic_label();
                    traps.push((trap, logical + 1, pending));
                    Some(trap)
                } else {
                    if matches!(b, Div | Rem) && !matches!(right,Imm(d) if d!=0 && d != -1) {
                        charge(a, logical + 1, &mut pending);
                    }
                    None
                };
                binary(a, *b, left, right, trap);
                stack.push(Acc);
            }
            Op::Jump(t) => {
                charge(a, logical + 1, &mut pending);
                materialize(a, &mut stack, base);
                let dest = labels[*t];
                dynasm!(a;jmp =>dest);
                stack.clear();
            }
            Op::Branch { when, target, keep } => {
                charge(a, logical + 1, &mut pending);
                let v = stack.pop()?;
                materialize(a, &mut stack, base);
                load(a, v);
                if *keep {
                    save(a, Acc, offset(base + stack.len()));
                }
                let dest = labels[*target];
                dynasm!(a;test rax,rax);
                if *when {
                    dynasm!(a;jne =>dest);
                } else {
                    dynasm!(a;je =>dest);
                }
            }
            Op::Check(..) => {
                charge(a, logical + 1, &mut pending);
                let test = stack.pop()?;
                materialize(a, &mut stack, base);
                load(a, test);
                dynasm!(a;test rax,rax;jz ->check);
            }
            Op::Call(_, argc, _) => {
                charge(a, logical + 1, &mut pending);
                let site = sites.iter().find(|s| s.call_pc == pc)?;
                let leaf = callee(img, f, pc)?;
                let n = stack.len().checked_sub(*argc)?;
                materialize(a, &mut stack[..n], base);
                for (i, &v) in stack[n..].iter().enumerate() {
                    save(a, v, offset(c.slots + i));
                }
                stack.truncate(n);
                let done = a.new_dynamic_label();
                let result = offset(base + n);
                emit(
                    a,
                    img,
                    leaf,
                    c.slots,
                    site.pc_base,
                    Some((done, result)),
                    &[],
                )?;
                dynasm!(a;=>done);
                stack.push(Mem(result));
            }
            Op::Return => {
                charge(a, logical + 1, &mut pending);
                let result = stack.pop()?;
                if let Some((target, dst)) = exit {
                    save(a, result, dst);
                    dynasm!(a;jmp =>target);
                } else {
                    save(a, result, offset(base));
                    dynasm!(a;xor eax,eax;jmp ->done);
                }
            }
            Op::Native(_) => return None,
        }
    }
    for (label, through, mut amount) in traps {
        dynasm!(a; =>label);
        charge(a, through, &mut amount);
        dynasm!(a;jmp ->overflow);
    }
    Some(())
}

fn operands(a: &mut Assembler, left: Place, right: Place) {
    match right {
        Acc => dynasm!(a;mov r11,rax),
        Imm(value) => dynasm!(a;mov r11,QWORD value),
        Mem(src) => dynasm!(a;mov r11,[rcx+src]),
    }
    load(a, left);
}

fn binary(
    a: &mut Assembler,
    op: Binary,
    mut left: Place,
    mut right: Place,
    trap: Option<DynamicLabel>,
) {
    use Binary::*;
    // For positive constant d and k=floor(log2 d), M=ceil(2^(64+k)/d).
    // The rounding bias of x*M/2^(64+k) is < 1/d for every i64 x.
    // For non-powers of two it is strictly negative for negative x, so
    // arithmetic floor plus one in that case gives truncation toward zero,
    // even on a negative exact multiple. M's high bit is set, so signed
    // high multiplication by (M-2^64) must be corrected by adding x.
    if matches!(op, Div | Rem) {
        if let Imm(d) = right {
            if d == 1 {
                load(a, left);
                if matches!(op, Rem) {
                    dynasm!(a;xor eax,eax);
                }
                return;
            }
            if d > 1 && (d as u64).is_power_of_two() {
                let k = d.ilog2() as i8;
                // Add the sign-dependent bias before arithmetic shift to
                // preserve truncation towards zero on negative dividends.
                load(a, left);
                dynasm!(a;mov r11,rax;mov rdx,rax;sar rdx,63;shr rdx,BYTE (64-k);add rax,rdx;sar rax,BYTE k);
                if matches!(op, Rem) {
                    dynasm!(a;shl rax,BYTE k;sub r11,rax;mov rax,r11);
                }
                return;
            }
            if d > 1 && d <= i32::MAX as i64 && !(d as u64).is_power_of_two() {
                let k = d.ilog2();
                let m = (1u128 << (64 + k)).div_ceil(d as u128) as i64;
                load(a, left);
                dynasm!(a;mov r11,rax;mov rdx,QWORD m;imul rdx;add rdx,r11
                    ;sar rdx,BYTE k as i8;mov rax,r11;shr rax,63;add rax,rdx);
                if matches!(op, Rem) {
                    dynasm!(a;imul rax,rax,d as i32;sub r11,rax;mov rax,r11);
                }
                return;
            }
        }
    }
    if right == Acc && matches!(op, Add | Mul | Eq | Ne) {
        std::mem::swap(&mut left, &mut right);
    }
    if let Some(fail) = trap {
        if let Imm(x) = right {
            if let Ok(n) = i32::try_from(x) {
                load(a, left);
                match op {
                    Add => dynasm!(a;add rax,n;jo =>fail),
                    Sub => dynasm!(a;sub rax,n;jo =>fail),
                    _ => dynasm!(a;imul rax,rax,n;jo =>fail),
                }
                return;
            }
        }
        operands(a, left, right);
        match op {
            Add => dynasm!(a;add rax,r11;jo =>fail),
            Sub => dynasm!(a;sub rax,r11;jo =>fail),
            _ => dynasm!(a;imul rax,r11;jo =>fail),
        }
        return;
    }
    operands(a, left, right);
    match op {
        Div | Rem => {
            if !matches!(right,Imm(n) if n!=0 && n != -1) {
                dynasm!(a;test r11,r11;jz ->zero;cmp r11,-1;jne >safe
                        ;mov rdx,QWORD i64::MIN;cmp rax,rdx;je ->overflow;safe:);
            }
            dynasm!(a;cqo;idiv r11);
            if matches!(op, Rem) {
                dynasm!(a;mov rax,rdx);
            }
        }
        _ => {
            dynasm!(a;cmp rax,r11);
            match op {
                Eq => dynasm!(a;sete al),
                Ne => dynasm!(a;setne al),
                Lt => dynasm!(a;setl al),
                Le => dynasm!(a;setle al),
                Gt => dynasm!(a;setg al),
                _ => dynasm!(a;setge al),
            }
            dynasm!(a;movzx eax,al);
        }
    }
}
