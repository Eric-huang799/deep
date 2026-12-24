"""End-to-end application acceptance. Use a fresh scratch directory, never a user repository."""
import argparse
import hashlib
import json
import random
import shutil
import statistics
import subprocess
import time
from pathlib import Path

import mega_gen as model

BASE = Path(__file__).resolve().parents[1]
TOOL = BASE / "deep.exe"
SRC = BASE / "examples/warehouse"


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def check(value, message):
    if not value:
        raise RuntimeError(str(message)[:800])


def measure(root, large, count):
    root.mkdir(parents=True)
    binary = digest(TOOL)
    events = []

    def cmd(*args, code=None, stdin=None):
        start = time.perf_counter_ns()
        proc = subprocess.run([TOOL, "--compact", *args], cwd=root, input=stdin, capture_output=True, timeout=180)
        ms = (time.perf_counter_ns() - start) / 1e6
        rows = proc.stdout.splitlines()
        answer = json.loads(rows.pop())
        check(answer["ok"] == (code is None) and answer.get("code") == code and
              proc.returncode == int(code is not None), (args, answer))
        events.append(dict(command=list(args), ms=ms, result=answer))
        if stdin is not None:
            return [json.loads(r)["value"] for r in rows], ms
        return answer

    shutil.copytree(SRC, root/"suite")
    key = cmd("pkg","check","suite")["lock_sha256"]
    check(cmd("pkg","tree","suite")["packages"] == 4,"transitive dependency")
    release = cmd("pkg","build","suite","prod","v0")
    check(key == release["lock_sha256"] and release["value"]["value"] == 3375,release)
    rate = root/"suite/deps/tax/1.0.0/src/rates.deep"
    rate.write_bytes(rate.read_bytes()+b"\n")
    cmd("pkg","build","suite","unapproved","bad", code="E_LOCKFILE")
    check(not (root/"unapproved").exists(),"lock mismatch created files")
    bad = cmd("patch","prod","v0","bad","rates.amount","suite/bad.body", code="E_UNPROVEN")
    check(bad["counterexample"]["args"] == [37],"expected proof witness at caller")
    cmd("patch","prod","v0","v1","rates.amount","suite/reduced.body")
    cmd("rollback","prod","v1","v2","v0","rates.amount")
    cmd("audit","prod","v1")

    rng = random.Random(7801)
    lines = []
    expected = []
    stock = {}
    for i in range(count):
        sku = rng.choice(["part", "零件", "bolt", "🍊", "NUT", "胶带"])
        qty, price = rng.randint(1,1000), rng.randint(0,1000000)
        gross = qty * price
        lines.append(f"{sku}|{qty}|{price}")
        stock[sku.upper()] = stock.get(sku.upper(),0) + qty
        expected.append({"ok":dict(sku=sku.upper(),quantity=qty,gross=gross,reserve=gross//10,available=gross-gross//10)})
    data = ("\n".join(lines)+"\n").encode()
    (root/"orders").write_bytes(data)
    (root/"second").write_bytes(("\n".join(lines[count//2:])+"\n").encode())
    (root/"first").write_bytes(("\n".join(lines[:count//2])+"\n").encode())
    (root/"mixed").write_bytes(data + b"x|bad|42\n")
    times = {1:[],4:[],8:[]}
    file_hash = None
    for trial in range(5):
        order = [1,4,8]
        rng.shuffle(order)
        for jobs in order:
            name = f"output{trial}_{jobs}.jsonl"
            rec = cmd("task","prod","v2","app.invoice","orders",name,str(jobs))
            check(rec["rows"]==count and rec["evidence_match"],rec)
            times[jobs].append(events[-1]["ms"])
            raw = root/name
            if file_hash is None:
                file_hash = digest(raw)
            check(digest(raw)==file_hash and [json.loads(l) for l in raw.read_bytes().splitlines()]==expected,name)
    sample=min(512,count)
    sample_rows=("\n".join(lines[:sample])+"\n").encode()
    stream, stream_ms = cmd("stream","prod","v2","app.invoice",stdin=sample_rows)
    check(stream==expected[:sample],"stream values")
    (root/"sample").write_bytes(sample_rows)
    cmd("task","prod","v2","app.invoice","sample","small.jsonl","1")
    task_ms=events[-1]["ms"]
    check([json.loads(s) for s in (root/"small.jsonl").read_bytes().splitlines()]==stream,"stream vs task")
    before=digest(root/"small.jsonl")
    cmd("task","prod","v2","app.invoice","sample","small.jsonl","1",code="E_EXISTS")
    check(digest(root/"small.jsonl")==before,"existing result overwritten")
    result = cmd("fold","prod","v2","stock.move","mixed","broken",code="E_ASSERT")
    check(result["row"]==count+1 and not (root/"broken").exists(),"late failure published partial result")
    cmd("fold","prod","v2","stock.move","first","s1")
    cmd("fold","prod","v2","stock.move","second","s2","s1")
    cmd("fold","prod","v2","stock.move","orders","s3")
    recovered = {k:int(v) for k,v in (piece.split(":") for piece in (root/"s2").read_text(encoding="utf8").split(","))}
    check(stock==recovered and digest(root/"s2")==digest(root/"s3"),"checkpoint resume")
    metrics = dict(exe_sha256=binary, source_lock=key, cases=count, trials=5, seed=7801, ordered_sha256=file_hash,
                   median_ms={k:statistics.median(v) for k,v in times.items()},rows_per_s={k:count*1000/statistics.median(v) for k,v in times.items()},
                   matched_stream_rows=sample,stream_ms=stream_ms,task_ms=task_ms,state=stock,
                   recovered=True,refused_row=result["row"],counterexample=bad["counterexample"])

    if large:
        repo = root/"graph"
        initial = model.generate(repo)
        spec = repo/"deep.ws"
        spec.write_bytes(spec.read_bytes().replace(b"root network\n",b"package depot network\nroot depot\n"))
        depot = repo/"packages/depot"
        depot.mkdir()
        for module in (root/"prod").glob("*.deep"):
            if module.is_file():
                shutil.copy2(module,depot/module.name)
        app = depot/"app.deep"
        text = app.read_text(encoding="utf8")
        text = text[:text.index("fn main()")] + """fn main() -> I64 { return deps.network(); }
fn funded(line: Text) -> Report {
    return Report(deps.network(), invoice(line));
}
"""
        text = text.replace("fn hold(", "record Report { funds: I64, invoice: Response }\nfn hold(")
        app.write_bytes(text.encode())
        extra=[source.read_text(encoding="utf8") for source in depot.glob("*.deep")]
        project_key = cmd("ws","lock","graph")["lock_sha256"]
        check(cmd("ws","check-lock","graph")["lock_sha256"]==project_key,"workspace lock")
        first=cmd("ws","init","graph","r0","--locked")
        check(first["value"]==model.expected() and first["lock_sha256"]==project_key,first)
        target=model.target()
        (root/"edit.body").write_bytes(model.body(target,71).encode())
        new=cmd("ws","patch","graph","r0","r1",target,"edit.body")
        check(new["value"]==model.expected({target:71}) and new["verified"]==5,new)
        neg=cmd("ws","patch","graph","r1","bad","depot.rates.amount","suite/bad.body",code="E_UNPROVEN")
        check(neg["counterexample"]["args"]==[37],neg)
        cmd("ws","patch","graph","r1","r2","depot.rates.amount","suite/reduced.body")
        restored=cmd("ws","rollback","graph","r2","r3","r0","depot.rates.amount")
        check(restored["state"]==new["state"],"partial recovery")
        full=cmd("ws","rollback","graph","r3","r4","r0",target)
        check(full["state"]==first["state"],"complete recovery")
        hashes=[]
        for n in range(5):
            label=f"r{n}"
            name=f"report{n}.jsonl"
            cmd("ws","task","graph",label,"depot.app.funded","sample",name,"4")
            rows=[json.loads(l) for l in (root/name).read_bytes().splitlines()]
            check(len(rows)==sample,"missing rows")
            for row,invoice in zip(rows,expected):
                value=dict(invoice["ok"])
                if n==2:
                    value.update(reserve=value["gross"]//20,available=value["gross"]-value["gross"]//20)
                check(row==dict(funds=(first if n in (0,4) else new)["value"],invoice={"ok":value}),row)
            hashes.append(digest(root/name))
        check(hashes[0]==hashes[4] and hashes[1]==hashes[3] and len(set(hashes))==3,hashes)
        cmd("ws","fold","graph","r4","depot.stock.move","orders","sw")
        check(digest(root/"sw")==digest(root/"s2"),"workspace checkpoint")
        cmd("ws","audit","graph","r4")
        metrics["workspace"]=dict(packages=first["packages"], functions=initial["functions"]+sum(s.count("\nfn ") for s in extra),
            code_lines=initial["code_lines"]+sum(l.strip() not in ("","{","}") and not l.lstrip().startswith("//") for s in extra for l in s.splitlines()),
            workspace_lock=project_key,affected=new["verified"],sample_per_release=sample,output_sha256=hashes,
            prior=first["value"],after=new["value"],restored=full["value"],recovered=True)
    check(digest(TOOL)==binary,"executable changed")
    results=root/"results"
    results.mkdir()
    (results/"summary.json").write_text(json.dumps(metrics,ensure_ascii=False,indent=2)+"\n",encoding="utf8")
    (results/"events.jsonl").write_text("".join(json.dumps(e,ensure_ascii=False)+"\n" for e in events),encoding="utf8")
    print(json.dumps(metrics))


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("scratch",type=Path)
    p.add_argument("--large",action="store_true")
    p.add_argument("--rows",type=int,default=8192)
    options=p.parse_args()
    measure(options.scratch.resolve(),options.large,options.rows)
