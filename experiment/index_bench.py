"""Publish real versions and compare verified index reads with full manifest replay."""
import argparse
import hashlib
import json
import platform
import statistics
import subprocess
import tempfile
from pathlib import Path

from history import check, cold, require, session, source, table, verify


def digest(data):
    return hashlib.sha256(data).hexdigest()


def replay(base, releases):
    """Independently trace the durable chain; never inspect index bytes here."""
    key = (base / "HEAD").read_text(encoding="ascii")
    history = []
    for i in range(releases, 0, -1):
        require(len(key) == 64 and all(c in "0123456789abcdef" for c in key), key)
        raw = (base / "objects" / key).read_bytes()
        require(digest(raw) == key, "loose digest", i)
        _, version, parent, action, *_ = raw.decode("utf-8").splitlines()[0].split()
        require(version == f"v{i}", version)
        history.append(dict(version=version, release=key, action=action))
        key = parent
    require(key == "-", "history did not terminate")
    return history


def run(exe, wd, out, n, repeats):
    repo = wd / "repo"
    repo.mkdir()
    source(repo / "app.deep",
           "module app; fn main()->Pair {return native.pair(billing.fee(),billing.tax());}")
    source(repo / "billing.deep",
           "module billing; fn fee()->I64 {return 1;} fn tax()->I64 {return 17;}")
    source(repo / "checks.deep", "module checks; fn test_fee()->Bool {return native.first(app.main())>=1;}"
           "fn test_tax()->Bool {return native.second(app.main())==17;}")
    base = repo / ".deep"
    tip = base / "HEAD"
    index = base / "index-v1"
    samples, commits, summaries = [], [], []
    values = {1: 1}

    def expect(reply, i):
        verify(reply, f"v{i}", dict(first=values[i], second=17))

    def observe(i, phase, expected):
        key = tip.read_text(encoding="ascii")
        series = {phase: [], "full": []}
        for j in range(1, repeats + 1):
            order = [phase, "full"]
            if j % 2 == 0:
                order.reverse()
            for mode in order:
                extra = ["--full"] if mode == "full" else []
                reply, ms, size = cold(exe, wd, "index-info", "repo", *extra)
                covered = 0 if mode == "full" else expected
                check(reply, ok=True, head=f"v{i}", version_count=i,
                      indexed=covered, loose=i-covered)
                require(tip.read_text(encoding="ascii") == key, "read advanced HEAD")
                samples.append(dict(releases=i, phase=phase, mode=mode, trial=j, ms=round(ms, 4),
                                    indexed=covered, loose=i-covered, reply_bytes=size))
                series[mode].append(ms)
        full, fast = (statistics.median(series[k]) for k in ("full", phase))
        files = list(index.glob("*.dhi"))
        row = dict(releases=i, phase=phase, indexed=expected, loose=i-expected,
                   trials=repeats, full_median_ms=round(full, 4), index_median_ms=round(fast, 4),
                   speedup=round(full/fast, 4), packs=len(files),
                   index_bytes=sum(f.stat().st_size for f in files))
        summaries.append(row)
        print(row, flush=True)

    expect(cold(exe, wd, "init", "repo", "v1")[0], 1)
    with session(exe, wd) as send:
        for i in range(1, n+1):
            if i > 1:
                if i % 50:
                    source(wd / "edit.body", "{return %d;}" % i)
                    values[i] = i
                    command = f"patch v{i-1} v{i} billing.fee edit.body"
                else:
                    values[i] = values[i-31]
                    command = f"rollback v{i-1} v{i} v{i-31} billing.fee"
                reply, ms, _ = send(command)
                expect(reply, i)
                check(reply, changed=["billing"])
                require(reply["compiled_count"] + reply["reused_count"] == 5,
                        "unexpected live function count", i, reply)
                commits.append(dict(version=i, operation=command.split()[0], expected=values[i],
                                    pack_due=int(i % 64 == 0), compiled=reply["compiled_count"],
                                    reused=reply["reused_count"], ms=round(ms, 4)))
            if i in (1, 64, 100, 500, n):
                observe(i, "auto", i - i % 64)
    table(out, "commits.csv", commits)
    expected = replay(base, n)
    key = expected[0]["release"]
    expected_log = dict(ok=True, head=f"v{n}", history=expected)

    def log_matches():
        actual = cold(exe, wd, "log", "repo")[0]
        require(actual == expected_log, "different ordered release chain")
        require(tip.read_text(encoding="ascii") == key, "HEAD moved")

    def rebuild():
        reply, elapsed, _ = cold(exe, wd, "checkpoint", "repo")
        check(reply, written=True, indexed=0, loose=n, version_count=n, head=f"v{n}")
        return round(elapsed, 4)

    log_matches()
    checkpoint_ms = rebuild()
    observe(n, "checkpoint", n)
    log_matches()
    # The oldest segment is shared by all newer tips. A cache miss must not
    # dereference unverified records or retry the bad segment for each tip.
    damaged = index / (expected[n - 64]["release"] + ".dhi")
    original = damaged.read_bytes()
    damaged.write_bytes(original[:-1] + bytes([original[-1] ^ 1]))
    fallback, fallback_ms, _ = cold(exe, wd, "index-info", "repo")
    check(fallback, ok=True, head=f"v{n}", indexed=0, loose=n, version_count=n)
    log_matches()
    repair_ms = rebuild()
    require(damaged.read_bytes() == original, "repair was not byte-identical")
    check(cold(exe, wd, "index-info", "repo")[0], indexed=n, loose=0)
    log_matches()
    # Reopen after repair and independently execute every saved version.
    with session(exe, wd) as send:
        for i in range(1, n+1):
            expect(send(f"run v{i}")[0], i)
    require(tip.read_text(encoding="ascii") == key, "HEAD moved")
    table(out, "opens.csv", samples)
    table(out, "open_summary.csv", summaries)
    return dict(head=key, ordered_log_matches=["auto", "checkpoint", "corrupt", "repaired"],
                checkpoint_ms=checkpoint_ms, corruption="last byte of oldest pack xor 1",
                fallback=fallback, fallback_ms=round(fallback_ms, 4), repair_ms=repair_ms,
                repaired_byte_identical=True, reexecuted=n, rollbacks=n//50)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path(__file__).resolve().parents[1]/"deep.exe")
    parser.add_argument("--out", type=Path, required=True, help="new output directory")
    parser.add_argument("--scratch", type=Path, help="existing parent for a temporary project")
    parser.add_argument("--releases", type=int, default=1000)
    parser.add_argument("--repeats", type=int, default=9)
    opts = parser.parse_args()
    require(64 <= opts.releases <= 10000 and 1 <= opts.repeats <= 100, "bad history size")
    exe = opts.exe.resolve(strict=True)
    out = opts.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    meta = dict(version=subprocess.check_output([str(exe), "--version"], text=True).strip(),
                sha256=digest(exe.read_bytes()), releases=opts.releases, repeats=opts.repeats,
                platform=platform.platform(), python=platform.python_version())
    print(meta, flush=True)
    with tempfile.TemporaryDirectory(prefix="deep-index-", dir=opts.scratch) as tmp:
        meta.update(run(exe, Path(tmp).resolve(), out, opts.releases, opts.repeats))
    require(digest(exe.read_bytes()) == meta["sha256"], "binary changed during benchmark")
    (out / "run.json").write_text(json.dumps(meta, indent=2)+"\n", encoding="utf-8")


if __name__ == "__main__":
    main()
