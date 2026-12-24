//! Deterministic, complete VM oracles on small domains. Check both the
//! optional abstract result and the gated result (including refined proofs).
use super::*;
use crate::{bytecode, parser};

#[derive(Default)]
struct Counts {
    programs: usize,
    concrete: usize,
    valid: usize,
    certified: usize,
    witnesses: usize,
}
impl Counts {
    fn check(&mut self, modules: &[String], inputs: &[Vec<Value>]) {
        let modules: Vec<_> = modules.iter().map(|m| parser::parse(m).unwrap()).collect();
        let funcs: BTreeMap<_, _> = modules
            .iter()
            .flat_map(|m| {
                m.functions
                    .iter()
                    .map(|f| (format!("{}.{}", m.name, f.name), f))
            })
            .collect();
        let sigs = funcs.iter().map(|(n, f)| (n.clone(), f.sig())).collect();
        let defs = funcs.iter().map(|(n, &f)| (n.as_str(), f)).collect();
        let compiled: BTreeMap<_, _> = funcs
            .iter()
            .map(|(n, f)| {
                let module = n.split_once('.').unwrap().0;
                (n.clone(), bytecode::compile(module, f, &sigs).unwrap())
            })
            .collect();
        let program = compiled.iter().map(|(n, c)| (n.clone(), c)).collect();
        let f = funcs["m.f"];
        let abstract_result = analyze_in("m.f", f, &defs);
        let report = checked_in("m.f", f, &program, &defs);
        let run = |args: Vec<Value>| {
            let mut fuel = 100_000;
            bytecode::run(&program, "m.f", args, &mut fuel)
        };
        let mut valid = true;
        for args in inputs {
            self.concrete += 1;
            let result = run(args.clone());
            if let Err(e) = result {
                // The supplied list is exactly the legal root input space.
                assert!(!(e.code == "E_REQUIRES" && e.context == "m.f"));
                assert_ne!(e.code, "E_FUEL");
                valid = false;
                for r in [&report, &abstract_result] {
                    assert_ne!(
                        r.status,
                        "proved",
                        "{args:?} {e:?} {} {modules:?}",
                        r.json()
                    );
                }
            }
        }
        if let Some(w) = &report.witness {
            assert!(inputs.contains(&w.args));
            let e = run(w.args.clone()).expect_err("spurious counterexample");
            let (context, code) = report.failure.unwrap();
            assert_eq!(context, e.context);
            assert_eq!(code, e.code);
            assert_eq!(
                w.result,
                if e.context == "m.f" {
                    e.witness.and_then(|x| x.result)
                } else {
                    None
                }
            );
            self.witnesses += 1;
        }
        self.programs += 1;
        self.valid += usize::from(valid);
        self.certified += usize::from(report.status == "proved");
    }
    fn log(&self, label: &str) {
        eprintln!("{label},programs={},valid={},certified={},invalid={},witnesses={},false_proofs=0,tuples={}",
            self.programs,self.valid,self.certified,self.programs-self.valid,self.witnesses,self.concrete);
    }
}

#[test]
fn generated_calls_and_aliases_cross_checked_on_all_inputs() {
    let mut state = 7072026u64;
    let mut next = |max: u64| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 32) % max
    };
    let inputs: Vec<_> = (-8..=8)
        .flat_map(|x| [false, true].map(|q| vec![Value::I64(x), Value::Bool(q)]))
        .collect();
    let mut counts = Counts::default();
    for _ in 0..768 {
        let a = next(9) as i64 - 4;
        let b = next(11) as i64 - 5;
        let shift = next(9) as i64 - 4;
        let op = ["+", "-", "*", "/", "%"][next(5) as usize];
        let rhs = [
            "y",
            "x",
            "3",
            "-1",
            "0",
            "9223372036854775807",
            "-9223372036854775808",
        ][next(7) as usize];
        let post = [
            "result==x",
            "result>=-64 && result<=64",
            "result*result>=0",
            "result==result",
            "result>=0",
            "result!=x",
        ][next(6) as usize];
        let pred = ["x>=y", "x==y", "x!=0", "y<0", "false", "true"][next(6) as usize];
        let arg = ["x", "x+1", "-x", "x*2", "x-1"][next(5) as usize];
        let leaf_check = ["true", "x>=y", "x!=0 || y<=10", "false"][next(4) as usize];
        // Repeated names, repeated actual arguments and intermediate local
        // bindings ensure the symbolic frame cannot leak parameter aliases.
        counts.check(
            &[
                format!(
                    "module m; fn f(x:I64,q:Bool)->I64 requires x>=-8 && x<=8; ensures {post}; {{
                return mid.g({arg}, q);
            }}"
                ),
                format!(
                    "module mid; fn g(x:I64,q:Bool)->I64 requires x>=-12 && x<=12; {{
                let y = x+({shift});
                if q {{ return item.h(y,y); }}
                return item.h(x,y);
            }}"
                ),
                format!(
                    "module item; fn h(x:I64,y:I64)->I64 {{
                if {pred} {{ assert {leaf_check}; return (x * ({a}) + ({b})) {op} {rhs}; }}
                return local(x);
            }}
            fn local(x:I64)->I64 {{ return x*({a})+({b}); }}"
                ),
            ],
            &inputs,
        );
    }
    counts.log("alias_grid");
    assert!(counts.certified > 50 && counts.witnesses > 200);
    assert_eq!(counts.concrete, 768 * 34);
}

#[test]
fn generated_induction_cross_checked_on_all_iterations() {
    let mut counts = Counts::default();
    for start in [-18, -3, 0, 2, 17] {
        for slope in [-7, -1, 0, 1, 8] {
            for dir in [-1, 1] {
                let (lo, hi, op, inc, steps) = if dir > 0 {
                    (start, start + 16, "<", "i+1", format!("n-({start})"))
                } else {
                    (start - 16, start, ">", "i-1", format!("({start})-n"))
                };
                let inputs: Vec<_> = (lo..=hi).map(|n| vec![Value::I64(n)]).collect();
                let step = if slope >= 0 {
                    format!("v+{slope}")
                } else {
                    format!("v-{}", -slope)
                };
                for (assertion, post, update) in [
                    (
                        "assert true;",
                        format!("result==3+({slope})*({steps})"),
                        step.clone(),
                    ),
                    (
                        "assert true;",
                        format!("result==2+({slope})*({steps})"),
                        step.clone(),
                    ),
                    ("assert i!=0;", "result==result".to_string(), step),
                    (
                        "assert true;",
                        "result==result".to_string(),
                        "v+9223372036854775807".to_string(),
                    ),
                    (
                        "assert true;",
                        "result==result".to_string(),
                        "v-9223372036854775807".to_string(),
                    ),
                ] {
                    counts.check(&[format!("module m; fn f(n:I64)->I64 requires n>={lo} && n<={hi}; ensures {post}; {{
                        var i={start}; var v=3;
                        while i{op}n {{ {assertion} v={update}; i={inc}; }}
                        return v;
                    }}")], &inputs);
                }
            }
        }
    }
    counts.log("loop_grid");
    assert_eq!(counts.programs, 250);
    assert!(counts.certified >= 50 && counts.witnesses >= 100);
}

#[test]
fn endpoints_unreachable_assertions_and_solver_limits() {
    let mut counts = Counts::default();
    let inputs: Vec<_> = (0..=8)
        .flat_map(|i| [i64::MIN + i, i64::MAX - i].map(|x| vec![Value::I64(x)]))
        .collect();
    for op in ["+", "-", "*", "/", "%"] {
        for v in [i64::MIN, -2, -1, 0, 1, 2, i64::MAX] {
            counts.check(
                &[format!(
                    "module m; fn f(x:I64)->I64
                requires x<={} || x>={}; ensures result==result;
                {{ if false {{ assert false; }} return x{op}({v}); }}",
                    i64::MIN + 8,
                    i64::MAX - 8
                )],
                &inputs,
            );
        }
    }
    counts.log("endpoint_grid");
    assert_eq!(counts.certified, counts.valid);
    for (source,expected) in [
        ("module m; fn f(x:I64,y:I64)->I64 requires x==y; ensures result==0; {return 0;}","unknown"),
        ("module m; fn f(x:I64,y:I64)->I64 requires x>=0 && x<=5 && y>=0 && y<=5 && x==y && x!=y; ensures result==0; {return 0;}","unknown"),
        ("module m; fn f()->I64 {if false {assert true;} return 0;}","unknown"),
        ("module m; fn f()->I64 ensures result==0; {if false {assert false;} return 0;}","proved"),
    ]{
        let module=parser::parse(source).unwrap();
        let f=&module.functions[0];
        let code=bytecode::compile("m",f,&BTreeMap::new()).unwrap();
        let result=checked("m.f",f,&BTreeMap::from([("m.f".to_owned(),&code)]));
        assert_eq!(result.status,expected,"{}",result.json());
        assert!(result.witness.is_none());
    }
}

#[test]
fn four_variable_affine_aliases_and_scaled_coefficients() {
    let mut inputs = Vec::new();
    for a in -1..=1 {
        for b in -1..=1 {
            for c in -1..=1 {
                for d in -1..=1 {
                    inputs.push(vec![
                        Value::I64(a),
                        Value::I64(b),
                        Value::I64(c),
                        Value::I64(d),
                    ]);
                }
            }
        }
    }
    let mut counts = Counts::default();
    for x in [-5, -1, 1, 8] {
        for y in [-7, 3, 5] {
            for z in [-4, 0, 1, 3] {
                for delta in [0, 1] {
                    counts.check(&[
                        format!("module m; fn f(a:I64,b:I64,c:I64,d:I64)->I64
                            requires a>=-1 && a<=1 && b>=-1 && b<=1 && c>=-1 && c<=1 && d>=-1 && d<=1;
                            ensures result + d == c * ({z}) + a * ({x}) + b * ({y});
                            {{ return fees.total(a,b,c,d); }}"),
                        format!("module fees; fn total(d:I64,c:I64,b:I64,a:I64)->I64 {{
                            let subtotal = d*({x}) + c*({y});
                            return b*({z}) + subtotal - a + {delta}; }}")
                    ], &inputs);
                }
            }
        }
    }
    counts.log("affine_grid");
    assert_eq!(counts.valid, 48);
    assert_eq!(counts.certified, 48);
    assert_eq!(counts.witnesses, 48);
}

#[test]
fn affine_overflow_and_excess_variables_do_not_disappear() {
    for (source,expected) in [
        ("(a:I64,b:I64)->I64 ensures result==a; {return a+b-b;}", "possible_overflow"),
        ("(a:I64,b:I64)->I64 requires a>=0 && a<=1000000000000 && b>=0 && b<=1000000000000;
            ensures result==a; {return a+b-b;}", "all_reachable_obligations"),
        ("(a:I64,b:I64,c:I64,d:I64,e:I64)->I64
            requires a>=0 && a<=2 && b>=0 && b<=2 && c>=0 && c<=2 && d>=0 && d<=2 && e>=0 && e<=2;
            ensures result==a+b+c+d; {return a+b+c+d+e;}", "postcondition_not_implied"),
        ("(a:I64,b:I64,c:I64,d:I64)->I64
            requires a>=-10 && a<=10 && b>=-10 && b<=10 && c>=-10 && c<=10 && d>=-10 && d<=10;
            ensures result==0; {return (a+b+c+d) / 9223372036854775807 / 9223372036854775807 / 9223372036854775807;}", "all_reachable_obligations"),
    ] {
        let m=parser::parse(&format!("module m; fn f{source}")).unwrap();
        let r=analyze("m.f",&m.functions[0]);
        assert_eq!(r.reason,expected, "{}",r.json());
    }
}
