"""Audit counted-loop, partition and dependency examples with independent oracles.
From the release root run python -B examples/proof070_replay.py --out replay070.json
"""
import argparse
import hashlib
import json
import shutil
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SOURCE = ROOT / "examples" / "proof070"


def require(ok, detail):
    if not ok:
        raise RuntimeError(str(detail)[:800])


def digest(file):
    return hashlib.sha256(file.read_bytes()).hexdigest()


def packed(value):
    return json.dumps(value, ensure_ascii=True, separators=(",", ":"))


def run(exe, tmp):
    repo = tmp / "fees"
    shutil.copytree(SOURCE, repo)
    sha = digest(exe)
    commands = 0

    def invoke(*args, code=None):
        nonlocal commands
        p = subprocess.run([exe, *map(str, args)], capture_output=True, timeout=30)
        commands += 1
        row = json.loads(p.stdout)
        require(p.returncode == (0 if code is None else 1), (args, row))
        require(row["ok"] == (code is None) and row.get("code") == code, row)
        return row

    def report(fn, version="v0"):
        r = invoke("prove", repo, fn, version)["static_proof"]
        require(r["status"] == "proved", r)
        if "solver" in r:
            require(r["solver"]["outcome"] == "covered", r)
            trace = "\n".join(packed(cell) for cell in r["partitions"])
            require(hashlib.sha256(trace.encode("ascii")).hexdigest() == r["solver"]["sha256"], r)
        replay = "".join(packed(s) + "\n" for s in r["vm_samples"])
        require(hashlib.sha256(replay.encode("ascii")).hexdigest() == r["vm_replay"]["sha256"], r)
        return r

    v0 = invoke("init", repo, "v0")
    require(v0["static_required"] == 4 and v0["value"] == 10, v0)
    first = report("app.total")
    require(first["call_depth"] == 2, first)
    require(set(first["leaf_functions"]) == {"pricing.quote", "pricing.service", "tariffs.units"}, first)
    inv, = first["loop_invariants"]
    require(inv["function"] == "tariffs.units" and inv["iterations"] == [0, 4096], inv)
    require(inv["step"] and inv["termination"] and inv["exit"] and inv["entry"], inv)
    rules = {v["variable"]: (v["initial"], v["stride"]) for v in inv["invariants"]}
    require(rules == {"fee": (0, 3), "i": (0, 1)}, inv)
    # Independently check all inductive states and transitions in this example.
    for tick in range(4097):
        i, fee = (rules[k][0] + rules[k][1] * tick for k in ("i", "fee"))
        require(i == tick and fee + 7 == 3 * tick + 7, tick)
        if tick < 4096:
            require(fee + 3 == 3 * (i + 1), tick)

    settlement = report("settlement.net")
    require(settlement["method"] == "interval-v2", settlement)
    require(set(settlement["leaf_functions"]) == {"pricing.gross", "pricing.release"}, settlement)
    for a, tax, delivery, refund in [
        (0, 0, 0, 0), (1200, 40, 3, 2000), (10**12, 10**9, 10**6, 0),
        (0, 0, 0, 10**12), (10**12, 10**9, 10**6, 10**12),
    ]:
        receipt = invoke("invoke", repo, "v0", "settlement.net", a, tax, delivery, refund)
        require(receipt["backend"] == "verify" and receipt["value"] + refund == a+tax+delivery, receipt)

    square = report("bounds.square")
    # The minimum and maximum of x*x follow directly on each sign interval.
    intervals = sorted(row["bounds"][0] for row in square["partitions"])
    cursor = -1000000
    for lo, hi in intervals:
        require(lo == cursor and lo <= hi and not (lo < 0 < hi), intervals)
        require(max(lo * lo, hi * hi) <= 1000000000000, intervals)
        cursor = hi + 1
    require(cursor == 1000001, cursor)
    for x in (-1000000, -8317, -1, 0, 1, 37, 1000000):
        receipt = invoke("invoke", repo, "v0", "bounds.square", x)
        require(receipt["backend"] == "verify" and receipt["value"] == x*x, receipt)

    dist = report("bounds.distance")
    require(dist["vm_replay"]["checked"] == 66, dist["vm_replay"])
    for x in range(11):
        for y in range(11):
            fits = lambda box: box[0][0] <= x <= box[0][1] and box[1][0] <= y <= box[1][1]
            cells = [s for s in dist["partitions"] if fits(s["bounds"])]
            require(len(cells) == 1, (x, y, cells))
            require(sum(map(fits, dist["input_regions"])) == int(x <= y), (x, y))
            if x <= y:
                require(cells[0]["outcome"] == "proved", cells[0])
                r = invoke("invoke", repo, "v0", "bounds.distance", x, y)
                require(r["backend"] == "verify" and r["value"] == y-x, r)
            else:
                invoke("invoke", repo, "v0", "bounds.distance", x, y, code="E_REQUIRES")

    head = repo / ".deep" / "HEAD"
    before = head.read_bytes()
    rejected = invoke("patch", repo, "v0", "bad", "tariffs.units", SOURCE/"bad.body", code="E_UNPROVEN")
    require(rejected["counterexample"] == {"function":"app.total","args":[37],"result":None}, rejected)
    require(head.read_bytes() == before, "rejected patch changed HEAD")

    # Replay the counterexample on a separate, unversioned file with the same
    # erroneous implementation. The gated candidate must remain unpublished.
    tmp_leaf = tmp / "tariffs.deep"
    original = (SOURCE/"tariffs.deep").read_text(encoding="utf8")
    tmp_leaf.write_text(original.split("{", 1)[0] + (SOURCE/"bad.body").read_text(encoding="utf8"), encoding="utf8")
    wrong = invoke("call", tmp_leaf, "units", 37, code="E_ENSURES")
    require(wrong["counterexample"]["result"] == 0, wrong)

    invoke("patch", repo, "v0", "v1", "tariffs.units", SOURCE/"direct.body")
    require(not report("app.total", "v1")["loop_invariants"], "stale loop evidence")
    invoke("rollback", repo, "v1", "v2", "v0", "tariffs.units")
    require(report("app.total", "v2") == first, "rollback proof differs")
    for version in ("v0", "v1", "v2"):
        require(invoke("audit", repo, version)["evidence_match"], version)
        for n in (0, 1, 37, 255, 4095, 4096):
            receipt = invoke("invoke", repo, version, "app.total", n)
            require(receipt["backend"] == "verify" and receipt["value"] == n*3+7, receipt)
    require(sha == digest(exe), "executable changed")
    return dict(exe_sha256=sha, commands=commands, files={p.name:digest(p) for p in sorted(SOURCE.iterdir()) if p.is_file()},
                recurrence_states=4097, received_inputs=121, admitted=66, excluded=55,
                square_cells=len(intervals), square_domain=2000001, call_depth=2,
                counterexample=rejected["counterexample"], candidate_head_preserved=True,
                restored=True, audits=3, reports=[first, square, dist, settlement])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=ROOT/"deep.exe")
    parser.add_argument("--out", type=Path)
    opt = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        result = run(opt.exe.resolve(strict=True), Path(tmp))
    if opt.out:
        with opt.out.open("x", encoding="utf8") as file:
            json.dump(result, file, indent=2)
            file.write("\n")
    print(packed({k:v for k,v in result.items() if k not in {"reports","files"}}))
