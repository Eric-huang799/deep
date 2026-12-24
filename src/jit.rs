//! Native leaf blocks for the Deep compiler's typed IR, Windows x86-64.
//! Only this module can manufacture or invoke a machine-code entry point.
//! No source name, source buffer, bytecode file or foreign symbol is executed.
use super::*;
use dynasmrt::{
    dynasm, x64::Assembler, AssemblyOffset, DynasmApi, DynasmLabelApi, ExecutableBuffer,
};
use std::collections::VecDeque;
use std::{cell::RefCell, rc::Rc};
#[path = "jit_scalar.rs"]
mod scalar;

fn jit_error(msg: &str) -> Error {
    Error::new("E_JIT", Pos::default(), msg)
}

// Each slot is exactly 16 bytes. Scalars have zero in the upper 64 bits.
// A Pair occupies both halves, preserving each signed integer's exact bits.
// Vectors contain four finite floats. Canonicalize signed zero at ingress
// so a comparison of the two halves implements Deep's numerical equality.
fn pack(v: Value) -> u128 {
    match v {
        Value::Data(_, i) => i as u128,
        Value::I64(x) => x as u64 as u128,
        Value::Bool(b) => b as u128,
        Value::Pair(a, b) => a as u64 as u128 | ((b as u64 as u128) << 64),
        Value::F32x4(a) => a.into_iter().enumerate().fold(0, |word, (i, x)| {
            let bits = if f32::from_bits(x) == 0.0 { 0 } else { x };
            word | ((bits as u128) << (i * 32))
        }),
    }
}
fn unpack(word: u128, ty: Ty) -> Value {
    match ty {
        Ty::Data(t) => Value::Data(t, word as u32),
        Ty::I64 => Value::I64(word as i64),
        Ty::Bool => Value::Bool(word != 0),
        Ty::Pair => Value::Pair(word as i64, (word >> 64) as i64),
        Ty::F32x4 => Value::F32x4(std::array::from_fn(|i| (word >> (i * 32)) as u32)),
    }
}

// Independent dataflow pass: reject inconsistent stack joins, invalid frame
// references and fallthrough past the function before emitting any code.
fn layout(code: &Code) -> DResult<(Vec<Option<usize>>, usize)> {
    let n = code.instructions.len();
    if n == 0 || n > 1_000_000 || code.slots >= MAX_SLOTS || code.sig.params.len() > code.slots {
        return Err(jit_error("invalid function layout"));
    }
    let mut depths = vec![None; n];
    let mut queue = VecDeque::from([(0usize, 0usize)]);
    let mut high = 0;
    while let Some((pc, h)) = queue.pop_front() {
        if pc >= n || h > 65536 {
            return Err(jit_error("branch or stack out of range"));
        }
        if let Some(old) = depths[pc] {
            if old != h {
                return Err(jit_error("inconsistent operand heights"));
            }
            continue;
        }
        depths[pc] = Some(h);
        high = high.max(h);
        let (op, pos) = &code.instructions[pc];
        let pop = |count: usize| h.checked_sub(count).ok_or_else(|| invalid(*pos));
        let next = match op {
            Op::Const(_) => h + 1,
            Op::Load(i) if *i < code.slots || (*i == code.slots && h >= 1) => h + 1,
            Op::Store(i) if *i < code.slots => pop(1)?,
            Op::Not | Op::Neg => pop(1)? + 1,
            Op::Binary(_) => pop(2)? + 1,
            Op::Jump(t) => {
                queue.push_back((*t, h));
                continue;
            }
            Op::Branch { keep, target, .. } => {
                let rest = pop(1)?;
                queue.push_back((*target, if *keep { h } else { rest }));
                rest
            }
            Op::Check(..) => pop(1)?,
            Op::Call(_, argc, _) => pop(*argc)? + 1,
            Op::Native(x) => pop(x.signature().0.len())? + 1,
            Op::Return if h == 1 => continue,
            _ => return Err(invalid(*pos)),
        };
        queue.push_back((pc + 1, next));
    }
    Ok((depths, code.slots + high))
}

pub struct Compiled {
    code: ExecutableBuffer,
    offsets: Vec<AssemblyOffset>,
    depths: Vec<Option<usize>>,
    slots: usize,
    token: Rc<()>,
    loop_candidate: bool,
    linked: RefCell<Option<scalar::Linked>>,
}
impl Compiled {
    pub fn bytes(&self) -> usize {
        self.code.len() + self.linked.borrow().as_ref().map_or(0, |x| x.code.len())
    }
}
pub type Image<'a> = BTreeMap<String, (&'a Code, &'a Compiled)>;

// RCX = frame base, R8 = remaining fuel. Return the IR instruction index
// in EAX[31:8] and a reason in EAX[7:0]. No native stack or indirect calls.
pub fn compile(f: &Code) -> DResult<Compiled> {
    let (depths, slots) = layout(f)?;
    let mut a = Assembler::new().map_err(|_| jit_error("code allocator unavailable"))?;
    let labels: Vec<_> = f
        .instructions
        .iter()
        .map(|_| a.new_dynamic_label())
        .collect();
    let mut offsets = vec![AssemblyOffset(0); labels.len()];
    let addr = |i: usize| (16 * i) as i32;
    for (pc, (op, _)) in f.instructions.iter().enumerate() {
        let Some(h) = depths[pc] else { continue };
        let base = addr(f.slots + h);
        let x = base - 16;
        let y = base - 32;
        let tag = (pc as i32) << 8;
        let here = labels[pc];
        offsets[pc] = a.offset();
        dynasm!(a; .arch x64; =>here
            ; mov r10d,tag
            ; cmp QWORD [r8],0
            ; je ->fuel
            ; dec QWORD [r8]);
        match op {
            Op::Const(v) => {
                let w = pack(*v);
                dynasm!(a; mov rax,QWORD w as i64; mov [rcx+base],rax
                    ; mov rax,QWORD (w>>64) as i64; mov [rcx+base+8],rax);
            }
            Op::Load(i) => {
                let off = addr(*i);
                dynasm!(a; movdqu xmm0,[rcx+off]; movdqu [rcx+base],xmm0);
            }
            Op::Store(i) => {
                let off = addr(*i);
                dynasm!(a; movdqu xmm0,[rcx+x]; movdqu [rcx+off],xmm0);
            }
            Op::Neg => dynasm!(a; neg QWORD [rcx+x]; jo ->overflow),
            Op::Not => dynasm!(a; xor QWORD [rcx+x],1),
            Op::Binary(b) => {
                use Binary::*;
                dynasm!(a; mov rax,[rcx+y]; mov r11,[rcx+x]);
                match b {
                    Add => dynasm!(a; add rax,r11; jo ->overflow),
                    Sub => dynasm!(a; sub rax,r11; jo ->overflow),
                    Mul => dynasm!(a; imul rax,r11; jo ->overflow),
                    Div | Rem => {
                        dynasm!(a; test r11,r11; jz ->zero
                            ; cmp r11,-1; jne >safe
                            ; mov rdx,QWORD i64::MIN; cmp rax,rdx; je ->overflow
                            ; safe: ; cqo; idiv r11);
                        if matches!(b, Rem) {
                            dynasm!(a; mov rax,rdx)
                        }
                    }
                    Eq | Ne => {
                        dynasm!(a; xor rax,r11; mov rdx,[rcx+y+8]; xor rdx,[rcx+x+8]; or rax,rdx);
                        if matches!(b, Eq) {
                            dynasm!(a; sete al)
                        } else {
                            dynasm!(a; setne al)
                        }
                        dynasm!(a; movzx eax,al; mov QWORD [rcx+y+8],0);
                    }
                    Lt | Le | Gt | Ge => {
                        dynasm!(a; cmp rax,r11);
                        match b {
                            Lt => dynasm!(a; setl al),
                            Le => dynasm!(a; setle al),
                            Gt => dynasm!(a; setg al),
                            _ => dynasm!(a; setge al),
                        }
                        dynasm!(a; movzx eax,al);
                    }
                }
                dynasm!(a; mov [rcx+y],rax);
            }
            Op::Jump(t) => {
                let dst = labels[*t];
                dynasm!(a; jmp =>dst);
            }
            Op::Branch { when, target, .. } => {
                let dst = labels[*target];
                dynasm!(a; cmp QWORD [rcx+x],0);
                if *when {
                    dynasm!(a; jne =>dst)
                } else {
                    dynasm!(a; je =>dst)
                }
            }
            Op::Check(..) => dynasm!(a; cmp QWORD [rcx+x],0; je ->check),
            Op::Call(..) => dynasm!(a; mov eax,tag+1; ret),
            Op::Native(..) => dynasm!(a; mov eax,tag+2; ret),
            Op::Return => dynasm!(a; mov eax,tag; ret),
        }
    }
    dynasm!(a
        ; ->fuel: ; lea eax,[r10+3]; ret
        ; ->overflow: ; lea eax,[r10+4]; ret
        ; ->zero: ; lea eax,[r10+5]; ret
        ; ->check: ; lea eax,[r10+6]; ret);
    let buf = a
        .finalize()
        .map_err(|_| jit_error("assembly could not be finalized"))?;
    Ok(Compiled {
        code: buf,
        offsets,
        depths,
        slots,
        token: Rc::new(()),
        loop_candidate: scalar::candidate(f, slots),
        linked: RefCell::new(None),
    })
}

pub fn run(img: &Image, name: &str, args: Vec<Value>, fuel: &mut u64) -> DResult<Value> {
    let (f, _) = img.get(name).ok_or_else(|| {
        Error::new(
            "E_UNAUTHORIZED_CALL",
            Pos::default(),
            "entry function unavailable",
        )
        .at(name)
    })?;
    if args.len() != f.sig.params.len() {
        return Err(Error::new(
            "E_ARITY",
            f.pos,
            format!(
                "'{}' expects {} arguments, got {}",
                name,
                f.sig.params.len(),
                args.len()
            ),
        )
        .at(name));
    }
    for (v, t) in args.iter().zip(&f.sig.params) {
        expect_type(f.pos, v.ty(), *t).map_err(|e| e.at(name))?
    }
    let packed: Vec<_> = args.into_iter().map(pack).collect();
    invoke(img, name, &packed, fuel, 1).map(|x| unpack(x, f.sig.ret))
}

fn invoke(img: &Image, name: &str, args: &[u128], fuel: &mut u64, depth: usize) -> DResult<u128> {
    let &(ir, native) = img.get(name).ok_or_else(|| jit_error("missing callee"))?;
    if args.len() != ir.sig.params.len() {
        return Err(invalid(ir.pos).at(name));
    }
    if native.loop_candidate && depth < MAX_FRAMES {
        if let Some(result) = scalar::try_run(img, ir, native, args, fuel) {
            return result;
        }
    }
    let mut words = vec![0u128; native.slots];
    words[..args.len()].copy_from_slice(args);
    let mut entry = 0usize;
    loop {
        if !matches!(native.depths.get(entry), Some(Some(_))) {
            return Err(invalid(ir.pos).at(name));
        }
        // Safety: the buffer is owned by this variant for the whole call.
        // layout checked every reachable memory offset and target. The generated
        // leaf uses Win64 volatile registers only; arguments occupy RCX/RDX/R8.
        let result = execute(&native.code, native.offsets[entry], &mut words, fuel);
        let pc = (result >> 8) as usize;
        let (op, pos) = ir.instructions.get(pc).ok_or_else(|| invalid(ir.pos))?;
        let top = ir.slots + native.depths[pc].ok_or_else(|| invalid(*pos))?;
        let error = |id, msg: &str| Error::new(id, *pos, msg).at(name);
        match (result & 255, op) {
            (0, Op::Return) => return Ok(words[ir.slots]),
            (1, Op::Call(callee, argc, _)) => {
                if depth >= MAX_FRAMES {
                    return Err(error("E_CALL_DEPTH", "call depth exceeds 128"));
                }
                let start = top - *argc;
                words[start] = invoke(img, callee, &words[start..top], fuel, depth + 1)?;
            }
            (2, Op::Native(kernel)) => {
                let types = kernel.signature().0;
                let start = top - types.len();
                let mut vals = types
                    .iter()
                    .enumerate()
                    .map(|(i, t)| unpack(words[start + i], *t))
                    .collect();
                kernel.execute(&mut vals, *pos).map_err(|e| e.at(name))?;
                words[start] = pack(vals[0]);
            }
            (3, _) => return Err(error("E_FUEL", "instruction budget exhausted")),
            (4, _) => return Err(overflow(*pos).at(name)),
            (5, _) => return Err(error("E_DIV_ZERO", "division or remainder by zero")),
            (6, Op::Check(id, msg)) => {
                // Do not rerun the failed function or read a caller's arguments.
                // The typed signature decodes this invocation's original words.
                let actual = args
                    .iter()
                    .zip(&ir.sig.params)
                    .map(|(&word, &ty)| unpack(word, ty))
                    .collect();
                let returned = if *id == "E_ENSURES" {
                    Some(unpack(
                        *words.get(ir.slots).ok_or_else(|| invalid(*pos).at(name))?,
                        ir.sig.ret,
                    ))
                } else {
                    None
                };
                return Err(error(id, msg).with_witness(actual, returned));
            }
            _ => return Err(invalid(*pos).at(name)),
        }
        entry = pc + 1;
    }
}

// Called only with an entry and frame size produced by the same layout pass.
// The optional linked variant has its own checks for all embedded frames.
fn execute(
    buffer: &ExecutableBuffer,
    offset: AssemblyOffset,
    words: &mut [u128],
    fuel: &mut u64,
) -> u32 {
    unsafe {
        type Block = unsafe extern "win64" fn(*mut u128, usize, *mut u64) -> u32;
        let block: Block = std::mem::transmute(buffer.ptr(offset));
        block(words.as_mut_ptr(), 0, fuel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn compare(src: &str, cases: impl IntoIterator<Item = (Vec<Value>, u64)>) {
        let m = crate::parser::parse(src).unwrap();
        let sigs = m
            .functions
            .iter()
            .map(|f| (format!("m.{}", f.name), f.sig()))
            .collect();
        let mut vm = BTreeMap::new();
        let mut compiled = BTreeMap::new();
        for f in &m.functions {
            let code = super::super::compile("m", f, &sigs).unwrap();
            compiled.insert(code.name.clone(), compile(&code).unwrap());
            vm.insert(code.name.clone(), code);
        }
        let img = vm
            .iter()
            .map(|(n, c)| (n.clone(), (c, &compiled[n])))
            .collect();
        for (args, budget) in cases {
            let mut left = budget;
            let mut right = budget;
            let a = super::super::run(&vm, "m.main", args.clone(), &mut left);
            let mut single = budget;
            let stepping =
                super::super::interpret::<false, _>(&vm, "m.main", args.clone(), &mut single);
            assert_eq!(
                (&a, left),
                (&stepping, single),
                "VM fusion on {src} args={args:?}, budget {budget}"
            );
            let b = run(&img, "m.main", args.clone(), &mut right);
            assert_eq!((a, left), (b, right), "{src} on {args:?}, budget {budget}");
        }
    }
    #[test]
    fn differential_integer_edges_and_predicates() {
        let edges = [
            i64::MIN,
            i64::MAX,
            -1,
            0,
            1,
            2,
            -2,
            i64::MIN + 1,
            i64::MAX - 1,
            123456789,
            -9283746567,
        ];
        for op in ["+", "-", "*", "/", "%", "==", "!=", "<", "<=", ">", ">="] {
            let ty = if ["+", "-", "*", "/", "%"].contains(&op) {
                "I64"
            } else {
                "Bool"
            };
            let mut cases = vec![];
            for &x in &edges {
                for &y in &edges {
                    cases.push((vec![Value::I64(x), Value::I64(y)], 300));
                }
            }
            let mut v = 101u64;
            for _ in 0..1000 {
                v = v.wrapping_mul(6364136223846793005).wrapping_add(1);
                cases.push((
                    vec![Value::I64(v as i64), Value::I64(v.rotate_right(29) as i64)],
                    300,
                ))
            }
            compare(
                &format!("module m; fn main(x:I64,y:I64)->{ty}{{return x {op} y;}}"),
                cases,
            );
        }
    }
    #[test]
    fn differential_fuel_branches_and_calls() {
        compare(
            "module m;
          fn inc(x:I64)->I64 requires x>=0; ensures result>x; {return x+1;}
          fn sentinel()->Bool{return true;}
          fn main(x:I64)->I64 ensures result<10; {
             var i=0; while i<x && sentinel(){i=inc(i);}
             if x<0 || !sentinel(){return inc(-x);}
             assert x!=7; return i;
          }",
            [i64::MIN, -1, 0, 7, 8, 11]
                .into_iter()
                .flat_map(|i| (0..400).map(move |n| (vec![Value::I64(i)], n))),
        );
        compare("module m;fn main()->I64{return main();}", [(vec![], 5000)]);
        compare(
            "module m;fn main()->I64 requires false; {return 1;}",
            [(vec![], 5000)],
        );
    }
    #[test]
    fn differential_vectors_and_local_slots() {
        compare(
            "module m;fn add(v:F32x4)->F32x4{return native.vector_add_f32(v,v);}
        fn main(i:I64)->I64{let a=native.f32x4(1,-2,3,4); let b=add(a);
        assert b!=a && b==native.f32x4(2,-4,6,8);return native.lane(b,i);}",
            (-1..=4).map(|i| (vec![Value::I64(i)], 1000)),
        );
        compare(
            "module m;fn main()->F32x4{var a=native.f32x4(1,2,3,4);var i=0;
            while i<150{a=native.vector_add_f32(a,a);i=i+1;}return a;}",
            [(vec![], 10000)],
        );
    }
    #[test]
    fn differential_pair_and_loop_exits() {
        let src = "module m;
            fn swap(p:Pair)->Pair { return native.pair(native.second(p),native.first(p)); }
            fn main(p:Pair)->Pair ensures result == p; {
                var q = p;
                var n = 0;
                while true {
                    n = n + 1;
                    while true { q = swap(q); break; }
                    if n == 1 { assert q == swap(p); }
                    else if n == 2 { break; }
                    else { assert false; }
                }
                assert q != native.pair(native.first(p), -17);
                return q;
            }";
        compare(
            src,
            [(i64::MIN, i64::MAX), (i64::MAX, i64::MIN), (0, 0), (3, -17)]
                .into_iter()
                .flat_map(|(x, y)| (0..160).map(move |n| (vec![Value::Pair(x, y)], n))),
        );
    }
    #[test]
    fn linked_scalar_uses_current_callee_and_current_positions() {
        let pair = |body: &str| {
            let src = format!(
                "module m; fn leaf(x:I64)->I64 {{ {body} }} fn main()->I64 {{
                var i=0; var y=0; while i<3 {{y=y+leaf(i);i=i+1;}} return y; }}"
            );
            let m = crate::parser::parse(&src).unwrap();
            let sigs = m
                .functions
                .iter()
                .map(|f| (format!("m.{}", f.name), f.sig()))
                .collect();
            let make = |i: usize| {
                let code = super::super::compile("m", &m.functions[i], &sigs).unwrap();
                let machine = compile(&code).unwrap();
                (code, machine)
            };
            (make(0), make(1))
        };
        let (old, caller) = pair("return x+1;");
        let (edited, _) = pair("return x+5;");
        let (mut trap, _) = pair("return x/(x-1);");
        let eval = |leaf: &(Code, Compiled)| {
            let image = Image::from([
                ("m.leaf".to_string(), (&leaf.0, &leaf.1)),
                ("m.main".to_string(), (&caller.0, &caller.1)),
            ]);
            let result = run(&image, "m.main", vec![], &mut 1000);
            assert!(
                caller.1.linked.borrow().is_some(),
                "test must exercise the linked machine"
            );
            result
        };
        assert_eq!(eval(&old), Ok(Value::I64(6)));
        assert_eq!(eval(&edited), Ok(Value::I64(18)));
        assert_eq!(eval(&old), Ok(Value::I64(6)));
        let err = eval(&trap).unwrap_err();
        assert_eq!(err.code, "E_DIV_ZERO");
        assert_eq!(err.context, "m.leaf");
        let moved = Pos { line: 444, col: 27 };
        trap.0
            .remap(&BTreeMap::from([((err.pos.line, err.pos.col), moved)]));
        assert_eq!(eval(&trap).unwrap_err().pos, moved);
        assert_eq!(eval(&old), Ok(Value::I64(6)));
    }

    #[test]
    fn linked_scalar_budget_witness_and_residual_stack() {
        let src = "module m;
        fn leaf(a:I64,b:I64)->I64 requires a>=0 && b!=13; ensures result>=a && result<80; {
            assert b!=6;
            if b>8 || a==16 { return a*(b-1); }
            return a+b;
        }
        fn main(x:I64)->I64 ensures result>=0; {
            var i=0;var acc=0;
            while i<3 && (x!=99 || i==0) {
                acc = (acc+i) + (leaf(i+x,x+2) - leaf(i,2)) * (i+1);
                i=i+1;
            }
            return acc;
        }";
        compare(
            src,
            [
                -3,
                0,
                1,
                4,
                5,
                6,
                7,
                8,
                9,
                11,
                12,
                16,
                99,
                i64::MAX - 1,
                i64::MAX,
            ]
            .into_iter()
            .flat_map(|x| (0..320).map(move |n| (vec![Value::I64(x)], n))),
        );
        compare(
            "module m;fn test(a:I64)->Bool{ return a>3 || a==1; }
          fn main(x:I64)->Bool { var n=0; var b=false;
             while n<4{b=(b || test(x+n)) && !(x==n && b);n=n+1;} return b; }",
            (-3..7).flat_map(|x| (0..190).map(move |n| (vec![Value::I64(x)], n))),
        );
    }

    #[test]
    fn grouped_debits_preserve_the_first_error() {
        let src = "module m;
        fn leaf(n:I64)->I64 {return ((n*3+7)/8)*9 - n%16;}
        fn main(x:I64)->I64 {
            var i=0; var n=x;
            while i<3{
                if n>10 {n=leaf(n);} else {n=-n+17;}
                i=i+1;
            }
            return n;
        }";
        compare(
            src,
            [
                i64::MIN,
                i64::MIN + 1,
                -27,
                -1,
                0,
                10,
                11,
                i64::MAX / 3,
                i64::MAX,
            ]
            .into_iter()
            .flat_map(|x| (0..191).map(move |n| (vec![Value::I64(x)], n))),
        );
    }
    #[test]
    fn linked_scalar_division_and_remainder() {
        let mut state = 71u64;
        for d in [
            0,
            1,
            2,
            3,
            4,
            7,
            9,
            12,
            16,
            17,
            23,
            30,
            31,
            32,
            33,
            10000,
            100003,
            1234567891,
            2147483647,
            2147483648,
            4294967295,
            i64::MAX,
        ] {
            let mut cases = vec![
                i64::MIN,
                i64::MIN + 1,
                -d,
                -1,
                0,
                1,
                d,
                i64::MAX - 1,
                i64::MAX,
            ];
            for _ in 0..100 {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                let y = state as i64;
                let multiple = y / d.max(1) * d;
                cases.extend([
                    y,
                    multiple,
                    multiple.wrapping_add(1),
                    multiple.wrapping_sub(1),
                ]);
            }
            for op in ["/", "%"] {
                let src = format!(
                    "module m; fn main(x:I64)->I64 {{
                    var y=x;while true{{ y=y {op} {d};break;}}return y; }}"
                );
                compare(&src, cases.iter().map(|&x| (vec![Value::I64(x)], 100)));
            }
        }
    }

    #[test]
    fn inlining_respects_call_depth_and_control_flow() {
        let src = "module m;
            fn inc(v:I64)->I64 {return v+1;}
            fn limit()->I64 {var v=0;while v<2{v=inc(v);}return v;}
            fn main(n:I64)->I64 {if n==0{return limit();}return main(n-1);}";
        // Enter limit at depth 127 or 128. The latter must still reject its
        // child call, even if this exact body was inlined in the first case.
        compare(
            src,
            [125, 126, 127]
                .into_iter()
                .map(|n| (vec![Value::I64(n)], 5000)),
        );
        let src = "module m;
            fn carry(n:I64)->I64 ensures result>=0;{
                var j=n;
                while j>1{j=j/2;if j==3{break;}}
                return j;
            }
            fn main(a:I64)->I64{
                var n=a;var r=0;
                while n>0{r=carry(n)+r*2;n=n-1;}return r;
            }";
        compare(
            src,
            [0, 1, 7, 9]
                .into_iter()
                .flat_map(|n| (0..512).map(move |f| (vec![Value::I64(n)], f))),
        );
    }

    #[test]
    fn aggregate_loops_stay_on_the_generic_path() {
        let src = r#"module m;
           enum State { Paid, Held }
           record Row { tag: Text, n: I64, state: State }
           list Rows(Row, 3);
           fn pick(rows:Rows,j:I64)->Row {return Rows.get(rows,j);}
           fn main(n:I64,j:I64)->Row {
             var i=0;var values=Rows.empty();
             while i<n{
               values=Rows.push(values,Row("店",i*2+1,State.Held()));
               i=i+1;
             }
             let v=pick(values,j);
             assert v==Row("店",j*2+1,State.Held());
             return v;
           }"#;
        let sources = crate::Sources::from([("m".into(), src.into())]);
        let mut types = crate::data::Types::default();
        types.prepare(&sources, false, false).unwrap();
        let m = crate::parser::parse(src).unwrap();
        let sigs = m
            .functions
            .iter()
            .map(|f| (format!("m.{}", f.name), f.sig()))
            .collect();
        let code = super::super::compile("m", &m.functions[1], &sigs).unwrap();
        assert!(!compile(&code).unwrap().loop_candidate);
        compare(
            src,
            [(0, 0), (1, 0), (3, 2), (3, 3), (2, -1), (4, 0)]
                .into_iter()
                .flat_map(|(n, j)| (0..140).map(move |f| (vec![Value::I64(n), Value::I64(j)], f))),
        );
    }

    #[test]
    fn linked_scalar_machine_integer_edges() {
        let edges = [
            i64::MIN,
            i64::MAX,
            -1,
            0,
            1,
            2,
            -2,
            i64::MIN + 1,
            i64::MAX - 1,
            123456789,
        ];
        for expr in [
            "x+y",
            "x-y",
            "x*y",
            "x/y",
            "x%y",
            "x-(y-x)",
            "x/(y+x)",
            "x%-y",
            "(x-y)*(x+y)",
            "-(x+y)",
            "-x-y",
            "(x+1)-(y-2)",
            "x+(x+y)*(x-y)",
        ] {
            let src = format!(
                "module m; fn main(x:I64,y:I64)->I64 {{
                var z=0;var i=0;while i<2{{ z={expr};i=i+1;}}return z; }}"
            );
            compare(
                &src,
                edges.into_iter().flat_map(|x| {
                    edges.into_iter().flat_map(move |y| {
                        [0, 3, 8, 9, 10, 11, 20, 25, 100]
                            .into_iter()
                            .map(move |n| (vec![Value::I64(x), Value::I64(y)], n))
                    })
                }),
            );
        }
    }

    #[test]
    fn reject_invalid_layout_before_assembly() {
        let mut f = Code {
            name: "m.main".into(),
            slots: 0,
            pos: Pos::default(),
            deps: BTreeSet::new(),
            sig: Sig {
                params: vec![],
                ret: Ty::I64,
            },
            instructions: vec![],
        };
        for op in [Op::Load(5), Op::Return, Op::Jump(4), Op::Store(10), Op::Neg] {
            f.instructions = vec![(op, Pos::default())];
            assert!(layout(&f).is_err());
        }
    }
}
