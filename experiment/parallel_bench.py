"""Eight fresh Windows clients on identical copies of the full v0 fixture.

From the distribution run python -B experiment/parallel_bench.py --out results.
For an existing, untouched v0 of the same compiler, add --repo PATH. Supply
--exe PATH to test another executable (0.4.1 automatically skips batch).
All setup, independent verification, and cleanup occur outside measured spans.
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
import shutil
import subprocess
import tempfile
from threading import Barrier
import time

import mega_gen as model

HERE = Path(__file__).resolve().parents[1]
N = 8
ROUNDS = 5
GRAPH = model.graph()
SOURCE_SHA = "e01e64d842dbaa10b16cbebea28b14b22ffc152a0283bfdbd5c19b0f61e5cd17"


def check(ok, label):
    if not ok:
        raise ValueError(label)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def save(path, obj):
    path.write_bytes((json.dumps(obj, indent=2) + "\n").encode())


def table(path, rows):
    with path.open("x", newline="", encoding="utf8") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0]))
        w.writeheader()
        w.writerows(rows)


def quantiles(xs):
    xs = sorted(xs)
    if not xs:
        return None
    return dict(n=len(xs), median=round(median(xs), 4),
                p95=round(xs[math.ceil(.95*len(xs))-1], 4))


def run(exe, cwd, op, *args):
    command = ["ws", op, "repo", *args]
    argv = [str(exe), *command]
    start = time.perf_counter_ns()
    p = subprocess.run(argv, cwd=cwd, capture_output=True, timeout=180)
    end = time.perf_counter_ns()
    check(len(p.stdout.splitlines()) == 1, (command, p.returncode, p.stderr[:300]))
    reply = json.loads(p.stdout)
    check(p.returncode == (0 if reply["ok"] else 1), (command, p.returncode, reply))
    return dict(request=command, start_ns=start, end_ns=end,
                wall_ms=(end-start)/1e6, reply=reply)


def read(exe, cwd, op, *args):
    reply = run(exe, cwd, op, *args)["reply"]
    check(reply["ok"], reply)
    return reply


def fixture(repo):
    # Check the untouched import tree as well as the immutable release separately.
    digest = hashlib.sha256((repo/"deep.ws").read_bytes())
    for pkg in GRAPH:
        for f in sorted((repo/"packages"/pkg).glob("*.deep")):
            digest.update(f.relative_to(repo).as_posix().encode("ascii") + b"\0")
            digest.update(f.read_bytes()+b"\0")
    check(digest.hexdigest() == SOURCE_SHA, "expected the default complete mega_gen fixture")


def expected_closure(targets):
    if not targets:
        return set(GRAPH)
    touched = {name.split(".", 1)[0] for name in targets}
    for name, deps in GRAPH.items():
        if touched.intersection(deps):
            touched.add(name)
    return touched


def verify(reply, version, changes, targets):
    expected = model.values(changes)
    check(reply["version"] == version and reply["packages"] == len(GRAPH), version)
    check(reply["values"] == expected and reply["value"] == expected[model.ROOT],
          (version, "package or root oracle mismatch"))
    touched = expected_closure(targets)
    check(set(reply["validated"]) == touched and len(reply["validated"]) == len(touched)
          and reply["verified"] == len(touched)
          and reply["reused_packages"] == len(GRAPH)-len(touched), (version, "closure"))
    check(reply["tests"] == len(touched) and reply["observed"] == reply["sites"]
          and reply["proof"] == "not_proven", (version, "verification"))
    check(reply["cache_hits"]+reply["memory_hits"]+reply["compiled"] == reply["functions"],
          (version, "compilation accounting"))


def edits(kind, n):
    if kind == "module":
        names = [model.target(i) for i in range(N)]
    elif kind == "shops":
        # Eight distinct shop, ledger and reserve nodes, plus the shared network.
        names = [model.target(i, 17*i) for i in range(N)]
    else:
        names = [model.target(8)]*N
    return [(name, 50*(n-1)+i+1) for i, name in enumerate(names)]


def candidates(cwd, items):
    folder = cwd/"edits"
    folder.mkdir(exist_ok=True)
    lines = []
    for i, (name, delta) in enumerate(items):
        body = model.body(name, delta).encode("ascii")
        (folder/f"{i}.body").write_bytes(body)
        lines.append(f"{name} {i}.body\n")
    (folder/"plan.txt").write_bytes("".join(lines).encode("ascii"))


def confirm_source(exe, cwd, tag, changes, modules):
    matches = {}
    for mod in sorted(modules):
        r = read(exe, cwd, "show", mod, tag)
        source = r["source"]
        check(r["version"] == tag and source == model.module(mod, changes),
              (tag, mod, "missing or alien edit"))
        matches[mod] = sha(source.encode())
    return matches


def group(exe, cwd, kind, mode, n, base, changes, states):
    patches = edits(kind, n)
    candidates(cwd, patches)
    if mode == "merge":
        gate = Barrier(N)

        def writer(i):
            request = (base, f"v{n}-{i}", patches[i][0], f"edits/{i}.body")
            gate.wait(timeout=30)
            return run(exe, cwd, "merge", *request)

        with ThreadPoolExecutor(max_workers=N) as pool:
            rows = list(pool.map(writer, range(N)))
    else:
        rows = [run(exe, cwd, "batch", base, f"v{n}", "edits/plan.txt")]

    # These timestamps surround subprocess.run only. No client ever retries.
    total = (max(x["end_ns"] for x in rows)-min(x["start_ns"] for x in rows))/1e6
    overlap = (min(x["end_ns"] for x in rows)-max(x["start_ns"] for x in rows))/1e6
    if mode == "merge":
        check(overlap > 0, "not all eight clients were simultaneously in flight")
    by_parent = {}
    for i, row in enumerate(rows):
        updates = [patches[i]] if mode == "merge" else patches
        row["edits"] = updates
        row["round"] = n
        r = row["reply"]
        if r["ok"]:
            check(r["parent"] not in by_parent, "forked version chain")
            by_parent[r["parent"]] = row
        else:
            check(kind == "conflict" and r["code"] == "E_CONFLICT", (kind, r))
    wins = len(by_parent)
    check(wins == (1 if kind == "conflict" or mode == "batch" else N),
          (kind, mode, n, "unexpected successes", wins))
    tip = base
    accepted = 0
    while by_parent:
        check(tip in by_parent, (tip, "broken link"))
        row = by_parent.pop(tip)
        r = row["reply"]
        if mode == "merge":
            check(r["rebased"] == (tip != base), "rebase flag")
        else:
            check(r["edits"] == N and not r["rebased"], "batch receipt")
        tag = row["request"][4]
        check(tag not in states, "repeated label")
        changes.update(row["edits"])
        accepted += len(row["edits"])
        verify(r, tag, changes, [name for name, _ in row["edits"]])
        states[tag] = r["state"]
        # Verify each historical module immediately after replaying this winner.
        modules = {name.rsplit(".", 1)[0] for name, _ in row["edits"]}
        row["modules_checked"] = confirm_source(exe, cwd, tag, changes, modules)
        tip = tag

    status = read(exe, cwd, "status")
    check((status["version"], status["state"]) == (tip, states[tip]), (tip, "HEAD"))
    mods = {name.rsplit(".", 1)[0] for name in changes}
    all_modules = confirm_source(exe, cwd, tip, changes, mods)
    winners = [x["reply"] for x in rows if x["reply"]["ok"]]
    result = dict(round=n, base=base, head=tip, state=states[tip],
                  root=status["value"], module_sha256=sha(json.dumps(all_modules, sort_keys=True).encode()),
                  requests=len(rows), versions=wins, accepted_edits=accepted,
                  conflicts=len(rows)-wins, batch_wall_ms=total,
                  common_overlap_ms=overlap if mode == "merge" else "",
                  verified_packages=sum(r["verified"] for r in winners),
                  recompiled=sum(r["compiled"] for r in winners),
                  internal_retries=(sum(r["retries"] for r in winners)
                                    if all("retries" in r for r in winners) else ""))
    if all("carried" in r and "discarded" in r for r in winners):
        result["carried"] = sum(r["carried"] for r in winners)
        result["discarded"] = sum(r["discarded"] for r in winners)
    return tip, result, rows


def summary(groups, events):
    duration = sum(g["batch_wall_ms"] for g in groups)/1000
    winners = [x for x in events if x["reply"]["ok"]]
    def field(key):
        return quantiles([x["reply"][key]/1000 for x in winners if key in x["reply"]])
    reconciled = ({k: sum(g[k] for g in groups) for k in ("carried", "discarded")}
                  if all("carried" in g for g in groups) else {})
    return dict(requests=len(events), versions=len(winners),
                conflicts=len(events)-len(winners),
                accepted_edits=sum(g["accepted_edits"] for g in groups),
                total_measured_ms=round(1000*duration, 4),
                versions_per_sec=round(len(winners)/duration, 3),
                accepted_edits_per_sec=round(sum(g["accepted_edits"] for g in groups)/duration, 3),
                group_ms=quantiles([g["batch_wall_ms"] for g in groups]),
                all_clients_overlap_ms=quantiles([g["common_overlap_ms"] for g in groups
                                                   if g["common_overlap_ms"] != ""]),
                success_ms=quantiles([x["wall_ms"] for x in winners]),
                conflict_ms=quantiles([x["wall_ms"] for x in events if not x["reply"]["ok"]]),
                wait_ms=field("wait_us"), lock_ms=field("lock_us"),
                speculative_ms=field("speculative_us"),
                internal_retries=(sum(x["reply"]["retries"] for x in winners)
                                  if all("retries" in x["reply"] for x in winners) else None),
                verified_packages=sum(g["verified_packages"] for g in groups),
                module_checks=sum(len(x["modules_checked"]) for x in winners), **reconciled)


def scenario(exe, seed, cwd, kind, mode, baseline, out):
    shutil.copytree(seed/".deep-work", cwd/"repo"/".deep-work")
    first = read(exe, cwd, "status")
    check(first["version"] == "v0" and first["state"] == baseline, "nonidentical seed")
    head, changes, states = "v0", {}, {"v0": baseline}
    groups, events = [], []
    label = dict(scenario=kind, mode=mode)
    for n in range(1, ROUNDS+1):
        head, result, rows = group(exe, cwd, kind, mode, n, head, changes, states)
        groups.append({**label, **result})
        events.extend([{**label, **row} for row in rows])
        print(kind, mode, n, round(result["batch_wall_ms"], 2), "ms", flush=True)
    log = read(exe, cwd, "log")
    check(log["head"] == head and
          [(x["version"], x["state"]) for x in reversed(log["history"])] == list(states.items()),
          (label, "unexpected history"))
    audit = read(exe, cwd, "audit")
    verify(audit, head, changes, [])
    check(audit["evidence_match"] and audit["state"] == states[head], "audit failed")
    details = dict(last_audit=audit, history=log)
    if mode == "batch":
        # Put the invalid body last, after seven valid edits. None may be visible.
        bad = edits(kind, ROUNDS+1)
        bad[-1] = (bad[-1][0], -1)
        candidates(cwd, bad)
        before = (cwd/"repo/.deep-work/HEAD").read_bytes()
        rejected = run(exe, cwd, "batch", head, "bad", "edits/plan.txt")
        check(rejected["reply"].get("code") == "E_ENSURES" and not rejected["reply"]["ok"],
              rejected)
        check((cwd/"repo/.deep-work/HEAD").read_bytes() == before and
              read(exe, cwd, "log")["history"] == log["history"], "partial batch committed")
        details["negative"] = dict(edits=bad, invocation=rejected, head_unchanged=True,
                                   modules=confirm_source(exe, cwd, head, changes,
                                                          {k.rsplit(".", 1)[0] for k in changes}))
    save(out/f"{kind}_{mode}.json", details)
    return groups, events


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--repo", type=Path)
    cli.add_argument("--exe", type=Path, default=HERE/"deep.exe")
    cli.add_argument("--out", required=True, type=Path)
    args = cli.parse_args()
    exe = args.exe.resolve()
    out = args.out.resolve()
    repo = args.repo.resolve() if args.repo else None
    check(not repo or (repo != out and repo not in out.parents), "write results outside the project")
    version = subprocess.check_output([str(exe), "--version"], text=True).strip()
    check(version in ("Deep 0.4.1","Deep 0.5.0","Deep 0.6.0","Deep 0.7.0"), version)
    out.mkdir(parents=True, exist_ok=False)
    meta = dict(compiler=version, exe_sha256=sha(exe.read_bytes()), source_sha256=SOURCE_SHA,
                logical_cpu=os.cpu_count(), platform=platform.platform(),
                python=platform.python_version(), groups=ROUNDS, clients=N)
    outcomes, times, raw = {}, [], []
    with tempfile.TemporaryDirectory(prefix="parallel-", dir=out.parent) as tmp:
        # Only init reads the source tree. All releases reside in .deep-work.
        root = Path(tmp)
        if repo is None:
            repo = root/"repo"
            model.generate(repo)
            read(exe, root, "init", "v0")
        fixture(repo)
        shutil.copytree(repo/".deep-work", root/"check/repo/.deep-work")
        baseline = read(exe, root/"check", "audit")
        verify(baseline, "v0", {}, [])
        check(baseline["evidence_match"] and
              len(read(exe, root/"check", "log")["history"]) == 1, "expected pristine v0")
        meta["v0_state"] = baseline["state"]
        for kind in ("module", "shops", "conflict"):
            modes = ["merge"]
            if version in ("Deep 0.5.0","Deep 0.6.0","Deep 0.7.0") and kind != "conflict":
                modes.append("batch")
            before = None
            for mode in modes:
                with tempfile.TemporaryDirectory(dir=root) as sub:
                    groups, rows = scenario(exe, repo, Path(sub), kind, mode, baseline["state"], out)
                fingerprints = [(g["state"], g["root"], g["module_sha256"]) for g in groups]
                if before is not None:
                    check(before == fingerprints, (kind, "batch and individual states differ"))
                before = fingerprints
                outcomes[f"{kind}_{mode}"] = summary(groups, rows)
                times.extend(groups)
                raw.extend(rows)
    save(out/"summary.json", dict(environment=meta, results=outcomes))
    table(out/"rounds.csv", times)
    with (out/"requests.jsonl").open("x", encoding="utf8") as f:
        for row in raw:
            print(json.dumps(row, separators=(",", ":")), file=f)


if __name__ == "__main__":
    main()
