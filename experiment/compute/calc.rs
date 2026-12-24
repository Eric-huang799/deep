use std::{env,io::{self, BufRead},time::Instant,hint::black_box};
fn net(p: i64) -> i64 {
    let mut d = p / 30;
    if p >= 60000 { d = p / 12; }
    p - d - (p * 17 + 5000) / 10000
}
fn direct(seed: i64, count:i64) -> i64 {
    let mut p = seed;
    let mut total = 0;
    for _ in 0..count {
        p = (p * 73 + 41) % 100003;
        let mut d = p / 30;
        if p >= 60000 { d = p / 12; }
        total += p - d - (p * 17 + 5000) / 10000;
    }
    total
}
fn split(seed:i64, count:i64) -> i64 {
    let mut p = seed;
    let mut total = 0;
    for _ in 0..count {
        p = (p * 73 + 41) % 100003;
        total += net(p);
    }
    total
}
fn main() {
    let args: Vec<_> = env::args().collect();
    let f = if args[1]=="direct" { direct } else { split };
    let n = args[2].parse().unwrap();
    let run = |seed:i64| {
        let t = Instant::now();
        let value = black_box(f(black_box(seed),black_box(n)));
        let ns = t.elapsed().as_nanos();
        println!("{{\"value\":{value},\"ns\":{ns}}}");
    };
    if args.len()==4 {run(args[3].parse().unwrap())}
    else {for line in io::stdin().lock().lines() {run(line.unwrap().parse().unwrap())}}
}
