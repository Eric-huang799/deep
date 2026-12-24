"""Exercise actual releases, cold opens, historical reads and competing Deep writers."""
import argparse
import csv
import hashlib
import json
import math
import statistics
import subprocess
import tempfile
import threading
import time
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager
from pathlib import Path


def require(ok, *detail):
    if not ok:
        raise ValueError(detail)


def check(reply, **expected):
    require(all(reply.get(k) == v for k, v in expected.items()),
            expected, str(reply)[:500])


def verify(reply, label, value):
    check(reply, ok=True, version=label, backend="verify", value=value, test_count=2)


def table(out, name, rows):
    with (out / name).open("x", newline="", encoding="utf-8") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)


def source(path, text):
    path.write_bytes(text.encode("utf-8"))


def cold(exe, wd, *args):
    start = time.perf_counter_ns()
    proc = subprocess.run([str(exe), "--compact", *args], cwd=wd,
                          capture_output=True, timeout=90)
    result = json.loads(proc.stdout)
    elapsed = (time.perf_counter_ns() - start) / 1e6
    require(proc.returncode == 0 and result["ok"], args, str(result)[:400])
    return result, elapsed, len(proc.stdout)


@contextmanager
def session(exe, wd):
    p = subprocess.Popen([str(exe), "--compact", "serve", "repo"], cwd=wd,
                         stdin=subprocess.PIPE, stdout=subprocess.PIPE)

    def send(command, transcript=None):
        line = (command + "\n").encode("utf-8")
        start = time.perf_counter_ns()
        p.stdin.write(line)
        p.stdin.flush()
        raw = p.stdout.readline()
        reply = json.loads(raw)
        elapsed = (time.perf_counter_ns() - start) / 1e6
        if transcript is not None:
            transcript.update(command=line.decode("utf-8"), reply=raw.decode("utf-8"))
        return reply, elapsed, len(raw)

    try:
        yield send
        check(send("quit")[0], ok=True)
        require(p.wait(timeout=15) == 0, "serve failed")
    finally:
        if p.poll() is None:
            p.kill()
            p.wait()
        p.stdin.close()
        p.stdout.close()


def storage(repo, count):
    base = repo / ".deep"
    files = [f for f in base.rglob("*") if f.is_file()]
    return dict(releases=count, files=len(files),
                objects=sum(f.parent.name == "objects" for f in files),
                logical_bytes=sum(f.stat().st_size for f in files),
                head=(base / "HEAD").read_text(encoding="utf-8"))


def check_reload(reply, labels, full):
    check(reply, ok=True, head=labels[-1])
    if full:
        require([r["version"] for r in reply["history"]] == labels[::-1],
                "lost or reordered releases")
    else:
        check(reply, version_count=len(labels))
        require("history" not in reply, "compact reload unexpectedly included the full log")


def history(exe, wd, out, n, repeats, legacy, transcripts):
    repo = wd / "repo"
    repo.mkdir(parents=True)
    source(repo / "app.deep", "module app; fn main()->Pair {return native.pair(billing.fee(),billing.tax());}")
    source(repo / "billing.deep", "module billing; fn fee()->I64 {return 1;} fn tax()->I64 {return 17;}")
    source(repo / "checks.deep", "module checks; fn test_fee()->Bool {return native.first(app.main())>=1;}"
           "fn test_tax()->Bool {return native.second(app.main())==17;}")
    source(wd / "reject.body", "{return -1;}")
    head = repo / ".deep" / "HEAD"
    history_rows, samples, sizes = [], [], []
    expected = {}
    checkpoints = sorted({i for i in [1, 100, 500, 1000, n] if i <= n})

    def inspect(reply, index):
        verify(reply, f"v{index}", {"first": expected[index], "second": 17})

    def sample(kind, index, trial, result):
        reply, ms, size = result
        if kind == "cold_policy":
            check(reply, ok=True, version=f"v{index}", baseline="v1")
        elif kind in ("reload", "reload_full"):
            full = legacy or kind == "reload_full"
            check_reload(reply, [f"v{i}" for i in range(1, index + 1)], full)
            if full:
                require(reply["history"][0]["release"] == head.read_text(), "wrong HEAD")
        else:
            inspect(reply, 1 if kind.endswith("old") else index)
        samples.append(dict(releases=index, phase=kind, trial=trial, ms=round(ms, 4), bytes=size))

    expected[1] = 1
    inspect(cold(exe, wd, "init", "repo", "v1")[0], 1)
    with session(exe, wd) as send:
        for index in range(1, n + 1):
            if index > 1:
                if index % 50:
                    expected[index] = index
                    source(wd / "edit.body", "{return %d;}" % index)
                    command = f"patch v{index-1} v{index} billing.fee edit.body"
                    kind = "patch"
                else:
                    expected[index] = expected[index-31]
                    command = f"rollback v{index-1} v{index} v{index-31} billing.fee"
                    kind = "rollback"
                reply, elapsed, _ = send(command)
                inspect(reply, index)
                check(reply, changed=["billing"], compiled_count=1, reused_count=4)
                history_rows.append(dict(version=index, operation=kind, fee=expected[index],
                                         ms=round(elapsed, 4), compiled=reply["compiled_count"],
                                         reused=reply["reused_count"]))
            if index not in checkpoints:
                continue
            previous = head.read_bytes()
            check(send(f"patch v{index} bad billing.fee reject.body")[0], ok=False, code="E_TEST")
            require(head.read_bytes() == previous, "rejection advanced HEAD")
            sizes.append(storage(repo, index))
            # Prewarm the active version and v1; disjoint sources fit the variant cache.
            inspect(send("run v1")[0], 1)
            inspect(send("run")[0], index)
            for j in range(1, 31):
                for k in (["warm_head", "warm_old"] if j % 2 else ["warm_old", "warm_head"]):
                    sample(k, index, j, send("run v1" if k.endswith("old") else "run"))
            for j in range(1, repeats + 1):
                # Rotate the three cold operations so one isn't always first.
                ops = [("cold_head", ["run", "repo"]), ("cold_old", ["run", "repo", "v1"]),
                       ("cold_policy", ["policy", "repo"])]
                shift = j % 3
                for name, args in ops[shift:] + ops[:shift]:
                    sample(name, index, j, cold(exe, wd, *args))
                modes = [("reload", "reload"), ("reload_full", "--full reload")]
                for phase, command in modes if j % 2 else reversed(modes):
                    record = dict(releases=index, phase=phase) if j == 1 else None
                    sample(phase, index, j, send(command, record))
                    if record is not None:
                        transcripts.append(record)
                    sample("post_" + phase, index, j, send("run"))
            print("checked", index, "releases", sizes[-1], flush=True)
    # A new session rechecks *every* release after obtaining the full history from disk.
    with session(exe, wd) as send:
        for i in range(1, n + 1):
            inspect(send(f"run v{i}")[0], i)
        inspect(send("run")[0], n)
    table(out, "versions.csv", history_rows)
    table(out, "storage.csv", sizes)
    table(out, "reads.csv", samples)
    summaries = []

    def summary(start, end, phase, series):
        series = sorted(series)
        summaries.append(dict(start=start, end=end, phase=phase, n=len(series),
                              median_ms=round(statistics.median(series), 4),
                              nearest_p95_ms=series[math.ceil(.95*len(series))-1]
                              if len(series) >= 20 else "", max_ms=series[-1]))

    for count in checkpoints:
        for phase in sorted({r["phase"] for r in samples}):
            summary(count, count, phase, [r["ms"] for r in samples
                                          if r["releases"] == count and r["phase"] == phase])
    for begin, end in zip(checkpoints, checkpoints[1:]):
        for kind in ("patch", "rollback"):
            group = [r["ms"] for r in history_rows
                     if r["operation"] == kind and begin < r["version"] <= end]
            if group:
                summary(begin+1, end, kind, group)
    table(out, "summary.csv", summaries)


def race(exe, wd, out, rounds, writers, legacy):
    repo = wd / "repo"
    repo.mkdir(parents=True)
    values = [0] * writers

    def module():
        return "module fees;\n" + "".join("fn f%d()->I64 {return %d;}\n" % (i, v)
                                           for i, v in enumerate(values))

    # Per-writer digits are disjoint; inspect the exact module after each round too.
    def value():
        return sum(v * 100 ** i for i, v in enumerate(values))

    source(repo / "app.deep", "module app;fn main()->I64 {return " +
           "+".join(f"fees.f{i}()*{100**i}" for i in range(writers)) + ";}")
    source(repo / "fees.deep", module())
    source(repo / "checks.deep", "module checks; fn test_lower()->Bool {return app.main()>=0;}"
           "fn test_upper()->Bool {return app.main()<100000000;}")
    versions = {"v1": 0}
    verify(cold(exe, wd, "init", "repo", "v1")[0], "v1", 0)
    rows = []

    def head():
        return next(reversed(versions))

    def accepted(reply, label, i):
        values[i] = trial
        verify(reply, label, value())
        versions[label] = value()

    def sync(send):
        info = send("reload")[0]
        check_reload(info, list(versions), legacy)
        verify(send("run")[0], head(), value())

    def row(i, stage, parent, res):
        data, ms, _ = res
        rows.append(dict(trial=trial, writer=i, stage=stage, parent=parent, target=labels[i],
                         status="ok" if data["ok"] else data["code"],
                         result=data.get("value", ""), ms=round(ms, 4)))

    with ExitStack() as stack:
        peers = [stack.enter_context(session(exe, wd)) for _ in range(writers)]
        pool = stack.enter_context(ThreadPoolExecutor(max_workers=writers))
        for trial in range(1, rounds+1):
            base = head()
            labels = [f"r{trial}w{i}" for i in range(writers)]
            for i, send in enumerate(peers):
                source(wd / f"edit{i}.body", "{return %d;}" % trial)
                sync(send)
            gate = threading.Barrier(writers, timeout=30)

            def compete(i):
                command = f"patch {base} {labels[i]} fees.f{i} edit{i}.body"
                gate.wait()
                return peers[i](command)

            results = list(pool.map(compete, range(writers)))
            winners = [i for i, res in enumerate(results) if res[0]["ok"]]
            require(len(winners) == 1, "not exactly one winner", results)
            winner = winners[0]
            for i, res in enumerate(results):
                if i != winner:
                    require(res[0]["code"] in ("E_BUSY", "E_STALE"), "unexpected failure", res)
                row(i, "simultaneous", base, res)
            accepted(results[winner][0], labels[winner], winner)
            verify(cold(exe, wd, "run", "repo")[0], head(), value())
            for i in range(writers):
                if i == winner:
                    continue
                sync(peers[i])
                parent = head()
                res = peers[i](f"patch {parent} {labels[i]} fees.f{i} edit{i}.body")
                row(i, "serial_retry", parent, res)
                accepted(res[0], labels[i], i)
            verify(cold(exe, wd, "run", "repo")[0], head(), value())
            check(cold(exe, wd, "show", "repo", "fees")[0], source=module(), version=head())
    with session(exe, wd) as send:
        sync(send)
        check_reload(send("log")[0], list(versions), True)
        for label, result in versions.items():
            verify(send("run " + label)[0], label, result)
    table(out, "writers.csv", rows)
    print("race results", Counter((r["stage"], r["status"]) for r in rows), flush=True)


def count(transcripts, out):
    import tiktoken
    result = []
    for enc in ("o200k_base", "cl100k_base"):
        tokenizer = tiktoken.get_encoding(enc)
        for record in transcripts:
            command = len(tokenizer.encode_ordinary(record["command"]))
            reply = len(tokenizer.encode_ordinary(record["reply"]))
            result.append(dict(releases=record["releases"], phase=record["phase"],
                               encoding=enc, reply_bytes=len(record["reply"].encode("utf-8")),
                               command=command, reply=reply, total=command+reply))
    table(out, "reload_tokens.csv", result)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path(__file__).resolve().parents[1]/"deep.exe")
    parser.add_argument("--out", type=Path, required=True, help="new results directory")
    parser.add_argument("--scratch", type=Path, help="existing temporary parent directory")
    parser.add_argument("--releases", type=int, default=1000)
    parser.add_argument("--repeats", type=int, default=7)
    parser.add_argument("--writers", type=int, default=4)
    parser.add_argument("--rounds", type=int, default=10)
    parser.add_argument("--tokens", action="store_true", help="count first reload samples with tiktoken")
    parser.add_argument("--recount", type=Path, help="only recount a saved reload_messages.jsonl")
    opts = parser.parse_args()
    require(2 <= opts.releases <= 10000 and 1 <= opts.repeats <= 100, "bad history size")
    require(2 <= opts.writers <= 4 and 1 <= opts.rounds < 100, "bad race size")
    out = opts.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    if opts.recount:
        records = [json.loads(line) for line in opts.recount.read_text(encoding="utf-8").splitlines()]
        count(records, out)
        return
    exe = opts.exe.resolve(strict=True)
    meta = dict(version=subprocess.check_output([str(exe), "--version"], text=True).strip(),
                sha256=hashlib.sha256(exe.read_bytes()).hexdigest(), releases=opts.releases,
                repeats=opts.repeats, writers=opts.writers, rounds=opts.rounds)
    print(meta, flush=True)
    legacy = meta["version"] == "Deep 0.3.0"
    transcripts = []
    with tempfile.TemporaryDirectory(prefix="deep-history-", dir=opts.scratch) as tmp:
        work = Path(tmp).resolve()
        history(exe, work/"chain", out, opts.releases, opts.repeats, legacy, transcripts)
        race(exe, work/"races", out, opts.rounds, opts.writers, legacy)
    (out/"run.json").write_text(json.dumps(meta, indent=2)+"\n", encoding="utf-8")
    with (out/"reload_messages.jsonl").open("x", encoding="utf-8") as stream:
        for item in transcripts:
            print(json.dumps(item), file=stream)
    if opts.tokens:
        count(transcripts, out)


if __name__ == "__main__":
    main()
