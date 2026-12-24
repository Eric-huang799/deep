"""A million-line settlement DAG where only secondary fields change.
Use python -B experiment/structured.py NEW_DIR [--generate-only].
"""
from pathlib import Path
from concurrent.futures import ThreadPoolExecutor
import subprocess, json, hashlib, argparse, threading, time
import mega_gen as base

EXE = Path(__file__).resolve().parents[1]/'deep.exe'
GRAPH = base.graph()
SHOPS = [p for p in GRAPH if p.startswith('shop')]


def check(ok, detail):
    if not ok:
        raise AssertionError(detail)


def default_rate(p):
    return 50 + 7*(int(p[-3:])%19)


def pair(a,b):
    return dict(first=a,second=b)


def reference(rates=None, blocked=()):
    v = base.values()
    o = {}
    for p in SHOPS:
        bps = (rates or {}).get(p,default_rate(p))
        cents, rem = divmod(v[p]*bps,10000)
        reserve = cents + int(rem>=5000)
        o[p] = dict(eligible=p not in blocked, allocation=pair(v[p]-reserve,reserve))
    for p, links in GRAPH.items():
        if p.startswith("ledger"):
            v[p] = sum(o[q]['allocation']['first'] for q in links if q not in blocked)
        elif p.startswith("reserve"):
            v[p] = sum(v[q] if q in blocked else o[q]['allocation']['second'] for q in links)
    paid = sum(v[p] for p in GRAPH['network'] if p.startswith('ledger'))
    held = sum(v[p] for p in GRAPH['network'] if p.startswith('reserve'))
    v['network'] = pair(paid, held)
    check(paid+held==sum(v[p] for p in SHOPS),"reference failed conservation")
    return v,o


def generate(repo):
    base.generate(repo)
    v,_=reference()
    total = sum(v[p] for p in SHOPS)
    cap = v['network']['second'] + 350_000_000
    manifest = (repo/"deep.ws").read_text('ascii').splitlines()
    manifest[-1:] = [f"output {p} eligible:Bool allocation:Pair" for p in SHOPS] + ["root network"]
    (repo/"deep.ws").write_bytes(("\n".join(manifest)+"\n").encode())
    for p,links in GRAPH.items():
        d = repo/"packages"/p
        app = d/"app.deep"
        test = d/"checks.deep"
        if p in SHOPS:
            text=app.read_text('ascii') + f"""
fn rate() -> I64
    ensures result >= 0 && result <= 500;
{{
    return {default_rate(p)};
}}

fn eligible() -> Bool {{
    return true;
}}

fn allocation() -> Pair {{
    let gross = main();
    let retained = (gross * rate() + 5000) / 10000;
    return native.pair(gross - retained, retained);
}}
"""
            app.write_bytes(text.encode())
        elif p.startswith(("ledger", "reserve")):
            body=["module app;","","fn main() -> I64 {","    var sum = 0;"]
            for q in links:
                if p.startswith("ledger"):
                    body += [f"    if deps.{q}__eligible() {{",
                             f"        sum = sum + native.first(deps.{q}__allocation());","    }"]
                else:
                    body += [f"    if deps.{q}__eligible() {{",
                             f"        sum = sum + native.second(deps.{q}__allocation());",
                             "    } else {",f"        sum = sum + deps.{q}();","    }"]
            app.write_bytes(("\n".join(body+["    return sum;","}",""])).encode())
            test.write_bytes(b"module checks;\nfn test_positive()->Bool {return app.main() >= 0;}\n")
        elif p=="network":
            paid,held=[base._balanced([f"deps.{q}()" for q in links if q.startswith(k)]) for k in ("ledger","reserve")]
            app.write_bytes(f"module app;\nfn main()->Pair {{\n    return native.pair({paid}, {held});\n}}\n".encode())
            test.write_bytes(f"""module checks;

fn test_conservation()->Bool {{
    let t=app.main();
    return native.first(t)+native.second(t)=={total};
}}

fn test_reserve_limit()->Bool {{
    return native.second(app.main())<={cap};
}}
""".encode())
    files=sorted((repo/"packages").rglob("*.deep"))
    h=hashlib.sha256((repo/"deep.ws").read_bytes())
    n,lines,code=0,0,0
    for f in files:
        data=f.read_bytes()
        h.update(f.relative_to(repo).as_posix().encode()+b'\0'+data+b'\0')
        n+=data.count(b'\nfn ')
        lines+=data.count(b'\n')
        code+=sum(x.strip() not in (b'', b'{', b'}') for x in data.splitlines())
    return dict(functions=n, lines=lines, code_lines=code, modules=len(files),
                packages=len(GRAPH), named_outputs=2*len(SHOPS), source_sha256=h.hexdigest(),
                total=total, max_held=cap, initial=v['network'])


def run(root):
    root.mkdir(parents=True,exist_ok=False)
    repo=root/'project'
    info=generate(repo)
    if args.generate_only:
        print(json.dumps(info))
        return
    results=root/'results'
    results.mkdir()
    info["exe_sha256"]=hashlib.sha256(EXE.read_bytes()).hexdigest()
    records=[]
    def call(op,*terms):
        cmd=['ws',op,'project',*terms]
        t=time.perf_counter_ns()
        proc=subprocess.run([str(EXE),*cmd],cwd=root, capture_output=True,timeout=120)
        end=time.perf_counter_ns()
        r=json.loads(proc.stdout)
        check(proc.returncode==(0 if r['ok'] else 1),cmd)
        records.append(dict(command=cmd, reply=r, elapsed_ms=(end-t)/1e6, start=t, end=end))
        return r
    def verify(r,rates=None,blocked=()):
        v,o=reference(rates,blocked)
        check(r['ok'] and r['values']==v and r['outputs']==o and r['value']==v['network'],str(r)[:500])
        return r
    def body(file,expr):
        (root/file).write_bytes(("{ return "+expr+"; }").encode())
    body('deny.body','false')
    body('rate.body','400')
    original=verify(call("init","v0"))
    # Two valid edits on unrelated functions conflict only at the sink.
    barrier=threading.Barrier(2)
    def submit(i):
        barrier.wait(timeout=10)
        return call("merge","v0","s"+str(i),SHOPS[i]+".app.eligible","deny.body")
    with ThreadPoolExecutor(max_workers=2) as pool:
        receipts=list(pool.map(submit,(0,1)))
    check(sum(r['ok'] for r in receipts)==1, receipts)
    win=next(i for i,r in enumerate(receipts) if r['ok'])
    rejected=receipts[1-win]
    check(rejected.get("code")=="E_TEST" and rejected["package"]=="network",rejected)
    name=SHOPS[win]
    confirmed=verify(receipts[win],blocked=[name])
    tip=confirmed['version']
    check(call("status")["state"]==confirmed["state"],"losing edit leaked")
    check(confirmed["values"][name]==original["values"][name] and confirmed["value"]!=original["value"],"ignored secondary field")
    back=verify(call("rollback",tip,"reset","v0",name+".app.eligible"))
    check(back["state"]==original["state"],"field did not roll back")
    (root/"change.plan").write_text("shop000.app.rate rate.body\nshop017.app.eligible deny.body\n",encoding="ascii")
    r=verify(call("batch","reset","settle","change.plan"),{"shop000":400},["shop017"])
    check(r["verified"]==7 and r["edits"]==2,"overlap counted twice")
    restored=verify(call("rollback","settle","partial","v0","shop000.app.rate"),blocked=["shop017"])
    check(restored["outputs"]["shop017"]==r["outputs"]["shop017"],"unrelated change lost")
    old=verify(call("audit","settle"),{"shop000":400},["shop017"])
    check(old["state"]==r["state"] and old["evidence_match"],"historical evidence")
    final=verify(call("rollback","partial","final","v0"))
    check(final['state']==original['state'] and verify(call('audit'))['evidence_match'],"full rollback")
    check(len(call("log")["history"])==6,"unpublished candidate in log")
    info.update(winner=tip, failed_check=rejected["context"], verified_packages=r["verified"],
                after_batch=r["value"], after_partial=restored["value"], final=final["value"],
                original_state=original["state"], final_state=final["state"])
    (results/'events.jsonl').write_text(''.join(json.dumps(r,separators=(',',':'))+'\n' for r in records),encoding='utf-8')
    (results/'summary.json').write_text(json.dumps(info,indent=2)+'\n',encoding='utf-8')
    print(json.dumps(info))


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path",type=Path)
    parser.add_argument("--generate-only",action="store_true")
    args=parser.parse_args()
    run(args.path)
