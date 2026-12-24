//! A separate executable check of selected inputs and the domain boundary.
//! Replay can only *reject* a proof. A successful sample never promotes an
//! unknown obligation to proved. Call before opening dynamic coverage tracking.
use super::*;
use crate::bytecode::{self, Code};
use std::collections::{BTreeMap, BTreeSet};

type Points = BTreeSet<Vec<i64>>;
const MAX_INSIDE: usize = 128;
const MAX_OUTSIDE: usize = 32;
const BUDGET: u64 = 16_384;

fn size(region: &Region) -> u128 {
    region.iter().fold(1u128, |n, &(lo, hi)| {
        n.saturating_mul((hi as i128 - lo as i128 + 1) as u128)
    })
}

fn enumerate(region: &Region, points: &mut Points) {
    let mut p: Vec<_> = region.iter().map(|r| r.0).collect();
    loop {
        points.insert(p.clone());
        let Some(i) = (0..p.len()).rev().find(|&i| p[i] < region[i].1) else {
            break;
        };
        p[i] += 1;
        for j in i + 1..p.len() {
            p[j] = region[j].0;
        }
    }
}

fn samples(regions: &[Region]) -> (bool, Points, Points) {
    let count = regions.iter().map(size).fold(0u128, u128::saturating_add);
    let all = count <= MAX_INSIDE as u128;
    let (mut inside, mut outside) = (Points::new(), Points::new());
    // Include both corners of every disjoint region before spending the
    // remainder on adjacent values and the signed zero boundary.
    for r in regions {
        if all {
            enumerate(r, &mut inside);
        } else {
            inside.insert(r.iter().map(|x| x.0).collect());
            inside.insert(r.iter().map(|x| x.1).collect());
        }
    }
    for r in regions {
        let mut p: Vec<_> = r.iter().map(|x| x.0).collect();
        for (i, &(lo, hi)) in r.iter().enumerate() {
            if !all && inside.len() < MAX_INSIDE {
                for v in [hi, lo.saturating_add(1), hi.saturating_sub(1), -1, 0, 1] {
                    if inside.len() < MAX_INSIDE && (lo..=hi).contains(&v) {
                        p[i] = v;
                        inside.insert(p.clone());
                    }
                }
            }
            // It is safe to include an already-covered point only as an
            // inside test. Neighbours may belong to another allowed region.
            if outside.len() < MAX_OUTSIDE {
                for v in [lo.checked_sub(1), hi.checked_add(1)].into_iter().flatten() {
                    if outside.len() >= MAX_OUTSIDE {
                        break;
                    }
                    p[i] = v;
                    if !regions
                        .iter()
                        .any(|q| q.iter().zip(&p).all(|(&(a, b), x)| (a..=b).contains(x)))
                    {
                        outside.insert(p.clone());
                    }
                }
            }
            p[i] = lo;
        }
    }
    (all, inside, outside)
}

pub(super) fn verify(
    r: &mut Report,
    f: &Function,
    program: &BTreeMap<String, &Code>,
) -> Analysis<()> {
    let (all, inside, mut outside) = samples(&r.regions);
    outside.retain(|point| {
        point
            .iter()
            .zip(&f.params)
            .all(|(v, (_, t))| *t != Ty::Bool || (0..=1).contains(v))
    });
    if inside.is_empty() || inside.len() > MAX_INSIDE {
        return Err((f.pos, "replay_invalid_domain"));
    }
    let budget = if r.loops.is_empty() {
        BUDGET
    } else {
        1_000_000
    };
    let mut fuel = budget;
    for (admitted, points) in [(true, &inside), (false, &outside)] {
        for p in points {
            let mut args = Vec::with_capacity(p.len());
            for (&v, (_, t)) in p.iter().zip(&f.params) {
                args.push(match t {
                    Ty::I64 => Value::I64(v),
                    Ty::Bool if v == 0 || v == 1 => Value::Bool(v == 1),
                    _ => return Err((f.pos, "replay_invalid_input")),
                });
            }
            let actual = args.iter().map(Value::json).collect::<Vec<_>>().join(",");
            let value = match bytecode::run(program, &r.name, args, &mut fuel) {
                Ok(v) if admitted && v.ty() == f.ret => v.json(),
                Err(e) if !admitted && e.code == "E_REQUIRES" && e.context == r.name => {
                    "null".to_owned()
                }
                Err(e) if e.code == "E_FUEL" => return Err((e.pos, "replay_fuel_limit")),
                Err(e) => return Err((e.pos, "replay_disagrees")),
                _ => return Err((f.pos, "replay_disagrees")),
            };
            r.samples.push(format!(
                r#"{{"args":[{actual}],"accepted":{admitted},"value":{value}}}"#
            ));
        }
    }
    let hash = crate::digest::hash((r.samples.join("\n") + "\n").as_bytes());
    let mode = if all { "all_reported_inputs" } else { "sample" };
    r.replay = Some(format!(
        r#"{{"status":"passed","mode":"{mode}","checked":{},"excluded":{},"fuel_used":{},"sha256":"{hash}"}}"#,
        inside.len(),
        outside.len(),
        budget - fuel
    ));
    Ok(())
}
