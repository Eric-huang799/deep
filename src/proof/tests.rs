use super::*;
use crate::parser;
fn report(definition: &str) -> Report {
    let m = parser::parse(&format!("module m; fn f{definition}")).unwrap();
    analyze("m.f", &m.functions[0])
}

#[test]
fn existing_contracts_have_affine_proofs() {
    let src = include_str!("../../examples/verified/billing.deep");
    for f in &parser::parse(src).unwrap().functions {
        let r = analyze(&format!("billing.{}", f.name), f);
        assert_eq!(r.status, "proved", "{}", r.json());
        assert!(r.brief().contains("\"status\":\"proved\""));
        assert!(r.json().contains("\"status\":\"assumed\""));
    }
}

#[test]
fn guards_cover_branches_short_circuit_and_mutation() {
    for source in [
        "(x:I64)->I64 requires x != 0 && x != -1; ensures result>=-10 && result<=10; {return 10/x;}",
        "(x:I64)->I64 requires x > -9223372036854775808; ensures result>=0; {if x<0 {return -x;} return x;}",
        "(x:I64)->I64 requires x>=0 && x<9223372036854775807; ensures result>x; {return x+1;}",
        "(x:I64)->I64 ensures result==0; {return x-x;}",
        "(x:I64)->I64 requires x==0 || x>=2; ensures result>0; {if x==0 {return 1;} return x;}",
        "(x:I64)->Bool ensures result; {return x==0 || 1/x<=1;}",
        "(x:I64)->Bool ensures result; {return x!=0 && 1/x<=1 || x==0;}",
        "(x:I64,b:Bool)->I64 ensures result>=0 && result<=5; {var y=0; if b {let t=5; y=t;} else {let t=2; y=t;} assert y>=2; return y;}",
        "(x:I64,z:Bool)->Bool requires x>=0; ensures result==z; {if !z {return false;} return z;}",
        "(x:I64)->I64 requires 7>=x && x>=-7; ensures result<=1 && result>=-1; {return x % 2;}",
        "(x:I64)->I64 requires x>=0 && x<=1000000000000; ensures result>=0 && result<=x; {return (x*400+5000)/10000;}",
        "(x:I64)->I64 requires x>=0 && x<=1000000000000; ensures result*10>=x && result*10<x+10; {if x==0 {return 0;} return 1+(x-1)/10;}",
        "(q:Bool)->Bool ensures result!=q; {if q {return false;} else {return true;}}",
        "(x:I64)->I64 ensures result == x; {if false {assert false;} else {assert x == x;} return x;}",
    ] {
        let r = report(source);
        assert_eq!(r.status, "proved", "{source}\n{}", r.json());
    }
}

#[test]
fn no_success_for_unsafe_unsupported_or_vacuous_paths() {
    for (source, reason) in [
        (
            "(x:I64)->I64 ensures result>x; {return x+1;}",
            "possible_overflow",
        ),
        (
            "(x:I64)->I64 ensures result==x; {let y=-x; return x;}",
            "possible_overflow",
        ),
        (
            "(x:I64)->I64 ensures result==0; {return x%-1;}",
            "possible_overflow",
        ),
        (
            "(x:I64)->I64 ensures result==0; {let y=x/-1; return 0;}",
            "possible_overflow",
        ),
        (
            "(x:I64)->I64 ensures result==0; {let y=x/x; return 0;}",
            "possible_zero_divisor",
        ),
        (
            "(x:I64)->I64 ensures result>=0; {if x==37 {return -1;} return 0;}",
            "postcondition_not_implied",
        ),
        (
            "(x:I64)->I64 ensures result>=0; {if x==37 {assert false;} return 0;}",
            "assertion_not_implied",
        ),
        (
            "(x:I64)->I64 ensures result>=0; {if x==37 {let z=3/0;} return 0;}",
            "possible_zero_divisor",
        ),
        (
            "(x:I64)->I64 ensures result>=0; {var y=0; if x==37 {y=-1;} return y;}",
            "postcondition_not_implied",
        ),
        (
            "(x:I64)->I64 requires x>0 && x<0; ensures result>=0; {return 0;}",
            "empty_precondition",
        ),
        (
            "(x:I64)->I64 requires x+1>x; ensures result>=0; {return 0;}",
            "possible_overflow",
        ),
        (
            "(x:I64)->I64 requires 1/x==1 && x!=0; ensures result>=0; {return 0;}",
            "possible_zero_divisor",
        ),
        (
            "(x:I64,y:I64)->I64 requires x==y; ensures result>=0; {return 0;}",
            "unsupported_precondition",
        ),
        (
            "(x:I64)->I64 ensures result>=0; {return f(x);}",
            "unsupported_call",
        ),
        (
            "(x:I64)->I64 ensures result>=0; {while x==1 {} return 0;}",
            "unsupported_loop",
        ),
        (
            "(x:Pair)->Pair ensures result==x; {return x;}",
            "unsupported_type",
        ),
        (
            "(x:I64)->I64 {if false {assert true;} return 0;}",
            "no_reachable_obligation",
        ),
        (
            "(x:I64)->I64 ensures result>=0; {let n=0; if x<0 {let k=1; return -k;} return n;}",
            "postcondition_not_implied",
        ),
    ] {
        let r = report(source);
        assert_eq!(
            (r.status, r.reason),
            ("unknown", reason),
            "{source}\n{}",
            r.json()
        );
        assert!(!r.json().contains("\"status\":\"proved\""));
    }
    assert_eq!(
        report("(x:I64)->I64 requires x>=0; {return x;}").status,
        "no_contract"
    );
}

#[test]
fn independent_limits_fail_closed() {
    let r = report(&format!(
        "()->I64 ensures result==0; {{{}return 0;}}",
        "assert true;".repeat(130)
    ));
    assert_eq!(r.reason, "site_limit");
    let r = report(&format!(
        "(x:I64,y:I64)->I64 ensures result==0; {{{}return 0;}}",
        "if x==y {}".repeat(8)
    ));
    assert_eq!(r.reason, "path_limit");
    let r = report(&format!(
        "()->I64 ensures result==0; {{var x=0;{}return x;}}",
        "x=x+0;".repeat(1100)
    ));
    assert_eq!(r.reason, "step_limit");
}

#[test]
fn signed_interval_operations_enclose_every_concrete_pair() {
    use domain::Abs;
    let pos = Pos::default();
    let env = vec![];
    let mut intervals = Vec::new();
    for lo in -4..=4 {
        for hi in lo..=4 {
            intervals.push(Abs::parameter(0, false).clipped(lo, hi).unwrap());
        }
    }
    // Different parameters have independent values; remove shared relations
    // by using separate symbolic indices. Projection is unavailable on purpose.
    for &a in &intervals {
        for interval in &intervals {
            let b = Abs::parameter(1, false)
                .clipped(interval.lo, interval.hi)
                .unwrap();
            for op in ["+", "-", "*", "/", "%"] {
                let v = a.arithmetic(b, op, &env, pos);
                if matches!(op, "/" | "%") && b.lo <= 0 && b.hi >= 0 {
                    assert!(v.is_err());
                    continue;
                }
                let v = v.unwrap();
                for x in a.lo..=a.hi {
                    for y in b.lo..=b.hi {
                        let z = match op {
                            "+" => x + y,
                            "-" => x - y,
                            "*" => x * y,
                            "/" => x / y,
                            "%" => x % y,
                            _ => unreachable!(),
                        };
                        assert!(v.lo <= z && z <= v.hi);
                    }
                }
            }
        }
    }
}

#[test]
fn recheck_actual_call_arguments_and_do_not_trust_callee_specs() {
    let run = |leaf: &str, body: &str| {
        let m=parser::parse(&format!(
            "module m; fn g(x:I64)->I64 {leaf} fn f(x:I64)->I64 requires x>=0 && x<=12; ensures result==x+2; {{ {body} }}"
        )).unwrap();
        let defs = BTreeMap::from([("m.g", &m.functions[0]), ("m.f", &m.functions[1])]);
        analyze_in("m.f", &m.functions[1], &defs)
    };
    let valid = "requires x>=1 && x<=13; ensures result>x; {return x+1;}";
    for body in ["return g(x+1);", "let y=m.g(x+1); return y;"] {
        let r = run(valid, body);
        assert_eq!(r.status, "proved", "{}", r.json());
        assert!(r.json().contains("\"leaf_functions\":[\"m.g\"]"));
    }
    assert_eq!(
        run("{let z=x+1; return z;}", "return g(x+1);").status,
        "proved"
    );
    assert_eq!(run("{return x+1;}", "return g(g(x));").status, "proved");
    for (leaf, body, why) in [
        (valid, "return g(x);", "callee_precondition_not_implied"),
        (
            "ensures result<x; {return x+1;}",
            "return g(x+1);",
            "callee_postcondition_not_implied",
        ),
        (
            "{return x+9223372036854775807;}",
            "return g(x);",
            "possible_overflow",
        ),
        ("{return x+1;}", "return g(x);", "postcondition_not_implied"),
        ("{return g(x);}", "return g(x+1);", "unsupported_call"),
        ("{return f(x);}", "return g(x+1);", "unsupported_call"),
        (
            "{let z=x+2; return z;}",
            "return g(x+1);",
            "postcondition_not_implied",
        ),
        (valid, "return g(g(x));", "callee_precondition_not_implied"),
    ] {
        let r = run(leaf, body);
        assert_eq!((r.status, r.reason), ("unknown", why), "{}", r.json());
    }
}

fn compile(definition: &str) -> (Function, crate::bytecode::Code) {
    let mut m = parser::parse(&format!("module m; fn f{definition}")).unwrap();
    let f = m.functions.pop().unwrap();
    let code = crate::bytecode::compile("m", &f, &std::collections::BTreeMap::new()).unwrap();
    (f, code)
}

#[test]
fn replay_covers_bools_boundaries_and_detects_mismatched_program() {
    let (f,code)=compile("(x:I64,y:Bool)->I64 requires x>=-2 && x<=2 && x!=0; ensures result==x; {if y {return x;} return x;}");
    let r = checked(
        "m.f",
        &f,
        &std::collections::BTreeMap::from([("m.f".to_owned(), &code)]),
    );
    assert_eq!(r.status, "proved", "{}", r.json());
    assert!(r
        .json()
        .contains("\"mode\":\"all_reported_inputs\",\"checked\":8"));
    assert!(r.json().contains("\"args\":[0,false],\"accepted\":false"));
    let (_, bad) = compile(
        "(x:I64,y:Bool)->I64 requires x>=-2 && x<=2 && x!=0; ensures result==x; {return 0;}",
    );
    let fail = checked(
        "m.f",
        &f,
        &std::collections::BTreeMap::from([("m.f".to_owned(), &bad)]),
    );
    assert_eq!((fail.status, fail.reason), ("unknown", "replay_disagrees"));
    let (_, wider) = compile("(x:I64,y:Bool)->I64 ensures result==x; {return x;}");
    let fail = checked(
        "m.f",
        &f,
        &std::collections::BTreeMap::from([("m.f".to_owned(), &wider)]),
    );
    assert_eq!((fail.status, fail.reason), ("unknown", "replay_disagrees"));
}

#[test]
fn replay_distinguishes_samples_and_resource_failure() {
    for (definition, mode) in [
        (
            "()->I64 ensures result==1; {return 1;}",
            "all_reported_inputs",
        ),
        ("(x:I64)->I64 ensures result==x; {return x;}", "sample"),
        (
            "(x:I64)->I64 requires x>=0 && x<=127; ensures result==x; {return x;}",
            "all_reported_inputs",
        ),
        (
            "(x:I64)->I64 requires x>=0 && x<=128; ensures result==x; {return x;}",
            "sample",
        ),
        (
            "(x:I64,y:I64)->I64 ensures result==x; {return x;}",
            "sample",
        ),
    ] {
        let (f, code) = compile(definition);
        let r = checked(
            "m.f",
            &f,
            &std::collections::BTreeMap::from([("m.f".to_owned(), &code)]),
        );
        assert_eq!(r.status, "proved", "{}", r.json());
        assert!(r.json().contains(&format!(r#""mode":"{mode}""#)));
    }
    let (f, code) = compile(&format!(
        "(x:I64)->I64 requires x>=0 && x<128; ensures result==0; {{var y=0;{}return y;}}",
        "y=y+0;".repeat(55)
    ));
    let r = checked(
        "m.f",
        &f,
        &std::collections::BTreeMap::from([("m.f".to_owned(), &code)]),
    );
    assert_eq!((r.status, r.reason), ("unknown", "replay_fuel_limit"));
}

#[test]
fn generated_contracts_cross_checked_over_entire_small_domain() {
    let mut proved = 0;
    let mut conservative = 0;
    let mut invalid = 0;
    let mut cases = 0;
    let mut certified = 0;
    let mut counterexamples = 0;
    for k in -4..=4 {
        for b in [-4, 0, 3] {
            for d in [-5, -3, -1, 1, 3, 5] {
                for condition in [
                    "result >= x",
                    "result <= x",
                    "result == x",
                    "result <= 3",
                    "result >= -3",
                    "result <= 40 && result >= -40",
                    "result * result >= 0",
                ] {
                    let (f,code)=compile(&format!("(x:I64)->I64 requires x>=-8 && x<=8; ensures {condition}; {{return (x*{k}+{b})/{d};}}"));
                    let program = std::collections::BTreeMap::from([("m.f".to_owned(), &code)]);
                    let mut valid = true;
                    for x in -8..=8 {
                        let mut fuel = 1000;
                        let verdict =
                            crate::bytecode::run(&program, "m.f", vec![Value::I64(x)], &mut fuel);
                        valid &= verdict.is_ok();
                        cases += 1;
                    }
                    let complete = checked("m.f", &f, &program);
                    if complete.status == "proved" {
                        assert!(valid, "{}", complete.json());
                        assert!(complete.witness.is_none());
                        certified += 1;
                    }
                    if let Some(w) = &complete.witness {
                        assert!(!valid);
                        let mut fuel = 1000;
                        let fail = crate::bytecode::run(&program, "m.f", w.args.clone(), &mut fuel)
                            .expect_err("reported input must really fail");
                        assert_eq!(fail.code, "E_ENSURES");
                        counterexamples += 1;
                    }
                    let r = analyze("m.f", &f);
                    if r.status == "proved" {
                        assert!(valid, "{}", r.json());
                        proved += 1;
                    } else if valid {
                        conservative += 1;
                    } else {
                        invalid += 1;
                    }
                }
            }
        }
    }
    eprintln!("proof_grid,proved={proved},valid_unknown={conservative},invalid_unknown={invalid},tuples={cases}");
    eprintln!("solver_grid,proved={certified},valid_unknown={},invalid={invalid},witnesses={counterexamples},false_proofs=0,tuples={cases}",proved+conservative-certified);
    assert_eq!(cases, 19278);
    assert_eq!(certified, proved + conservative);
    assert_eq!(counterexamples, invalid);
    assert!(proved > 100 && invalid > 100 && conservative > 0);
}

#[test]
fn signed_rounding_relations_enclose_concrete_values() {
    use domain::Abs;
    let pos = Pos::default();
    let x = Abs::parameter(0, false).clipped(-12, 12).unwrap();
    let env = vec![("x", x)];
    for k in -5..=5 {
        for bias in -5..=5 {
            for d in [-7, -3, -2, -1, 1, 2, 3, 7] {
                let op =
                    |v: Abs, sym: &str, n| v.arithmetic(Abs::constant(n), sym, &env, pos).unwrap();
                let a = op(op(op(x, "*", k), "+", bias), "/", d);
                let v = a.arithmetic(x, "-", &env, pos).unwrap();
                for input in -12..=12 {
                    let expected = (k * input + bias) / d - input;
                    assert!(v.lo <= expected && expected <= v.hi);
                }
            }
        }
    }
}
