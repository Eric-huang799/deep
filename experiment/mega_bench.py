"""End-to-end Windows measurements, one fresh CLI process per operation.

Run from the distribution using python -B experiment/mega_bench.py NEW_DIR.
Keep the directory to inspect the actual project, HEAD, receipts and timing rows.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import csv
import hashlib
import json
import math
import os
from pathlib import Path
import platform
from statistics import median
import subprocess
import shutil
from threading import Barrier
import time
import mega_gen as model

EXE = Path(__file__).resolve().parents[1] / 'deep.exe'


def check(ok, reason):
    if not ok:
        raise AssertionError(reason)


def save(path, obj):
    path.write_text(json.dumps(obj, indent=2) + "\n", encoding="utf8")


def stats(rows):
    x = sorted(rows)
    return dict(n=len(x), median_ms=round(median(x), 3),
                p95_ms=round(x[math.ceil(.95*len(x))-1], 3),
                min_ms=round(x[0], 3), max_ms=round(x[-1], 3))


def measure(root, leaves=128, items=800, rounds=5, repeats=5):
    root.mkdir(parents=True, exist_ok=False)
    out = root/"results"
    out.mkdir()
    meta = model.generate(root/"project", leaves, items)
    meta.update(exe_sha256=hashlib.sha256(EXE.read_bytes()).hexdigest(),
                platform=platform.platform(), cpu=platform.processor(),
                logical_cpu=os.cpu_count(), python=platform.python_version(),
                agents=8, rounds=rounds, repeats=repeats, primary_cache="forced disk")
    save(out/"model.json", meta)
    graph = model.graph(leaves)
    rows, batches = [], []
    changes = {}
    refs = {}
    head = "v0"

    def invoke(op, *args):
        plain = op.startswith("uncached_")
        cmd = (["ws", "--no-cache", op[9:], "plain", *args] if plain
               else ["ws", "--disk-cache", op, "project", *args])
        start = time.perf_counter_ns()
        res = subprocess.run([str(EXE), *cmd], cwd=root, capture_output=True, timeout=180)
        end = time.perf_counter_ns()
        check(len(res.stdout.splitlines()) == 1, (cmd, res.stderr, res.stdout[:400]))
        data = json.loads(res.stdout)
        check(res.returncode == (0 if data['ok'] else 1), (cmd, res.returncode))
        return dict(request=cmd, reply=data, wall_ms=(end-start)/1e6, started_ns=start, ended_ns=end)

    def capture(kind, result, code=None):
        row = dict(kind=kind, **result)
        reply = row["reply"]
        check(reply["ok"] == (code is None) and reply.get("code") == code, (kind, row))
        rows.append(row)
        with (out/"events.jsonl").open('a', encoding='utf8') as f:
            f.write(json.dumps(row, separators=(',', ':')) + '\n')
        return reply

    def run(kind, op, *args, code=None):
        return capture(kind, invoke(op, *args), code)

    def validate(r, label, target=None, config=None):
        expected = model.values(changes if config is None else config, leaves, items)
        active = set(graph) if target is None else {target.split('.')[0]}
        for p, deps in graph.items():
            if active.intersection(deps):
                active.add(p)
        check(r["version"] == label and r["values"] == expected and
              r["value"] == expected[model.ROOT], (label, "oracle mismatch"))
        check(set(r["validated"]) == active and r["verified"] == len(active)
              and r["reused_packages"] == len(graph)-len(active), (label, "bad closure"))
        check(r["tests"] == len(active) and r["observed"] == r["sites"]
              and r["proof"] == "not_proven", (label, "evidence mismatch"))
        check(r["cache_hits"] + r["memory_hits"] + r["compiled"] == r["functions"], label)
        if target is None:
            check(r['functions'] == meta['functions'] + meta['package_edges'], label)
        check(refs.setdefault(label, r['state']) == r['state'], (label, "state changed"))
        return r

    def body(name, delta, path='candidate.body'):
        (root/path).write_bytes(model.body(name, delta).encode('ascii'))
        return path

    def status(label):
        r = run('status', 'status')
        check((r["version"], r["state"]) == (label, refs[label]), label)

    def patch(kind, tag, name, delta):
        nonlocal head
        data = run(kind, "patch", head, tag, name, body(name, delta))
        changes[name] = delta
        validate(data, tag, name)
        head = tag

    def undo(kind, tag, name=None):
        nonlocal head
        target = [name] if name else []
        data = run(kind, "rollback", head, tag, "v0", *target)
        if name:
            changes.pop(name, None)
        else:
            changes.clear()
        validate(data, tag, name)
        if not changes:
            check(refs["v0"] == data["state"], "not an exact restoration")
        head = tag

    def module_check():
        src = run('inspect', 'show', 'shop000.book00')["source"]
        check(src == model.module(model.target(), changes, items), "lost or alien edit")

    print("Initial publication", flush=True)
    r = validate(run("init", "init", "v0"), head)
    check(r["value"] == meta["root_value"], "initial result")
    for i in range(repeats):
        # Alternate order to reduce run-order bias. Both paths redo VM and native.
        for op in (("run", "rebuild") if i % 2 == 0 else ("rebuild", "run")):
            r = validate(run(op, op), head)
            check(r["compiled"] == 0 if op == "run" else r["cache_hits"] == 0,
                  (op, "unexpected cold or warm counts", r))
        print("Replay", i + 1, flush=True)
    bad = model.target()
    for name in (bad, model.GLOBAL):
        d = run('preflight', 'impact', name)
        check(d['packages'] == (len(graph) if name == model.GLOBAL else 4), d)
    # Equal state and label sequence, varying only the bytecode cache option.
    # Unchanged proof receipts from both arms must have the same digest.
    shutil.copytree(root/"project"/".deep-work", root/"plain"/".deep-work",
                    ignore=shutil.ignore_patterns("cache"))
    for i in range(20):
        name = model.target(i % 8, i % leaves)
        base = head
        for use_cache in ([True, False] if i%2 == 0 else [False, True]):
            if use_cache:
                patch("leaf", f'p{i}', name, 200+i)
                undo("leaf_undo", f'u{i}', name)
            else:
                r = run("plain_leaf", "uncached_patch", base, f'p{i}', name, body(name, 200+i))
                validate(r, f'p{i}', name, {name:200+i})
                check(r["cache_hits"] == 0, name)
                r = run("plain_undo", "uncached_rollback", f'p{i}', f'u{i}', "v0", name)
                validate(r, f'u{i}', name, {})
                check(r["cache_hits"] == 0, name)
    print("20 patch and restore pairs", flush=True)
    for i in range(3):
        patch("global", f'g{i}', model.GLOBAL, 20+i)
        undo("global_undo", f'h{i}', model.GLOBAL)
    print("3 full fan-out pairs", flush=True)
    # Reject an invalid body, a stale strict edit and a failed ledger check. Negative controls must leave both HEAD and the source tree intact.
    run("rejected", "patch", head, "neg", bad, body(bad, -1), code="E_ENSURES")
    status(head)
    run("stale", "patch", "v0", "late", bad, body(bad, 9), code="E_STALE")
    status(head)
    (root/'bad.body').write_bytes(b'{ return 0; }')
    fail = run("downstream", "patch", head, "bad_root", "ledger00.app.main", "bad.body", code="E_TEST")
    check(fail["package"] == "ledger00", fail)
    status(head)

    def batch(index, overlap):
        nonlocal head
        base = head
        barrier = Barrier(8)
        tasks = []
        for i in range(8):
            name = model.target(8 if overlap else i)
            tag = f'c{index}-{i}' if overlap else f'm{index}-{i}'
            delta = 50*index+i+1+(400 if overlap else 0)
            tasks.append((name, tag, delta, body(name, delta, f'agent{i}.body')))
        def one(job):
            name, tag, _, path = job
            barrier.wait(timeout=15)
            return invoke("merge", base, tag, name, path)
        with ThreadPoolExecutor(max_workers=8) as pool:
            results = list(pool.map(one, tasks))
        kind = "same" if overlap else "disjoint"
        winners = {}
        for job, row in zip(tasks, results):
            r = row["reply"]
            if r["ok"]:
                capture(kind, row)
                check(r["parent"] not in winners, "split history")
                winners[r["parent"]] = (job, r)
            else:
                capture(kind+"_conflict", row, "E_CONFLICT")
                check(overlap, "unrelated function edit failed")
        check(len(winners) == (1 if overlap else 8), "wrong winner count")
        makespan = (max(x["ended_ns"] for x in results)-min(x["started_ns"] for x in results))/1e6
        batches.append(dict(kind=kind, round=index, successes=len(winners),
                            rebased=sum(r["rebased"] for _,r in winners.values()),
                            conflicts=8-len(winners), wall_ms=makespan))
        while winners:
            (name, tag, delta, _), r = winners.pop(head)
            check(r["rebased"] == (base != head), r["parent"])
            changes[name] = delta
            validate(r, tag, name)
            head = tag
        status(head)
        module_check()

    for i in range(rounds):
        batch(i, False)
        batch(i, True)
        print("Concurrency round", i+1, flush=True)
    final = head
    final_changes = dict(changes)
    undo('selective', 'select', model.target(3))
    module_check()
    # Historical evidence must continue to match even after editing the HEAD.
    check(validate(run("audit_before", "audit", final), final, config=final_changes)["evidence_match"], final)
    undo("restore_all", "restored")
    module_check()
    check(validate(run("audit_final", "audit"), head)["evidence_match"], head)
    check(validate(run("audit_initial", "audit", "v0"), "v0")["evidence_match"], "v0")
    log = run("history", "log")
    check({x["version"]:x["state"] for x in log["history"]} == refs
          and len(log["history"]) == len(refs), "release loss")
    auto = run("auto_index", "index-info")
    check(auto["version_count"] == len(refs) and auto["indexed"] == len(refs)//64*64, auto)
    run("checkpoint", "checkpoint")
    for i in range(9):
        for op in (("full","index") if i%2 else ("index","full")):
            r = run(op, "index-info", *(["--full"] if op=="full" else []))
            check(r["head"] == head and r["indexed" if op=="index" else "loose"] == len(refs), op)
    exported = run("export_restored", "export", head, "recovered")
    check(exported["modules"] == meta["modules"] and exported["state"] == refs["v0"], exported)
    origin = root/"project"
    files = [Path("deep.ws")] + [p.relative_to(origin) for p in (origin/"packages").rglob("*.deep")]
    recovered = root/"recovered"
    check(set(files) == {p.relative_to(recovered) for p in recovered.rglob("*") if p.is_file()},
          "unexpected or missing files in export")
    check(all((origin/p).read_bytes() == (recovered/p).read_bytes() for p in files), "export differs")
    save(out/"batches.json", batches)
    fields = 'kind wall_ms version value verified reused_packages workers cache_hits compiled memory_hits functions tests edges sites observed fuel wait_us rebased code'.split()
    with (out/"timings.csv").open('w', newline='', encoding='utf8') as f:
        writer = csv.DictWriter(f, fieldnames=fields, extrasaction='ignore')
        writer.writeheader()
        for row in rows:
            writer.writerow(dict(kind=row["kind"], wall_ms=row["wall_ms"], **row["reply"]))
    report = dict(versions=len(refs), exported_files_identical=len(files), initial_state=refs["v0"], final_state=refs[head],
                  final_concurrent=final, verified_vs_oracle=sum("values" in x["reply"] for x in rows),
                  timings={k:stats([x["wall_ms"] for x in rows if x["kind"]==k])
                           for k in sorted({x["kind"] for x in rows})})
    for k in ("disjoint","same"):
        batch_rows = [x for x in batches if x['kind']==k]
        report[k] = dict(success=sum(x["successes"] for x in batch_rows),
                         conflicts=sum(x["conflicts"] for x in batch_rows),
                         rebased=sum(x["rebased"] for x in batch_rows),
                         batch=stats([x["wall_ms"] for x in batch_rows]),
                         writes_per_sec=round(1000*sum(x["successes"] for x in batch_rows)/
                                              sum(x["wall_ms"] for x in batch_rows),2))
    save(out/"summary.json", report)
    print("Verified", len(refs), "releases. Results in", out, flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path", type=Path)
    parser.add_argument("--small", action="store_true", help="12 packages and one race round")
    args = parser.parse_args()
    measure(args.path, **(dict(leaves=4, items=40, rounds=1, repeats=1) if args.small else {}))
