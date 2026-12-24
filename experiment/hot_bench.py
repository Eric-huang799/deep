"""Independent-process and persistent-session measurements on a fresh workspace.

Run with Python 3.10+, using an empty/new output directory. --exe can point to
the old 0.4.1 binary to reproduce that arm. No installation or network needed.
"""
import argparse
import csv
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import shutil
from statistics import median
import subprocess
from queue import Queue
from threading import Thread
import time

import mega_gen as model


def require(truth, detail):
    if not truth:
        raise AssertionError(detail)


def save(path, obj):
    path.write_text(json.dumps(obj, indent=2) + "\n", encoding="utf-8")


def session_lines(pipe, queue):
    for line in pipe:
        queue.put(line)
    queue.put(b"")


class Client:
    """All command tokens are generated ASCII identifiers without whitespace."""

    def __init__(self, root, exe, mode, folder, cold=False):
        self.root, self.exe, self.mode = root, exe, mode
        self.dir = folder
        self.flags = {"plain": ["--no-cache"], "disk": ["--disk-cache"],
                      "serve_disk": ["--disk-cache"]}.get(mode, [])
        self.persistent = mode in ("serve", "serve_disk") and not cold
        self.proc = None

    def ask(self, phase, op, *args, error=None):
        if not self.persistent:
            cmd = ["ws", *self.flags, op, self.dir, *args]
            start = time.perf_counter_ns()
            p = subprocess.run([str(self.exe), *cmd], cwd=self.root, timeout=240,
                               capture_output=True)
            end = time.perf_counter_ns()
            result = p.stdout
            require(p.returncode == int(error is not None), (cmd, result[:360], p.stderr[:360]))
        else:
            cmd = [op, *args]
            payload = (" ".join(cmd) + "\n").encode("ascii")
            start = time.perf_counter_ns()
            if self.proc is None:
                self.queue = Queue()
                self.proc = subprocess.Popen(
                    [str(self.exe), "ws", *self.flags, "serve", self.dir], cwd=self.root,
                    stdin=subprocess.PIPE, stdout=subprocess.PIPE)
                Thread(target=session_lines, args=(self.proc.stdout, self.queue), daemon=True).start()
            self.proc.stdin.write(payload)
            self.proc.stdin.flush()
            result = self.queue.get(timeout=240)
            end = time.perf_counter_ns()
        require(len(result.splitlines()) == 1, (cmd, result[:360]))
        r = json.loads(result)
        require(r["ok"] == (error is None) and r.get("code") == error, (cmd, r))
        if self.mode == "plain":
            require(r.get("cache_hits", 0) == 0, cmd)
        if op in ("rebuild", "audit"):
            require(r["cache_hits"] == 0, cmd)
        record = dict(mode=self.mode, phase=phase, wall_ms=(end - start)/1e6,
                      request=cmd, reply=r)
        with (self.root/"results"/"events.jsonl").open("a", encoding="utf-8") as stream:
            stream.write(json.dumps(record, separators=(",", ":")) + "\n")
        return r

    def close(self):
        if self.proc is not None:
            self.ask("close", "quit")
            self.proc.stdin.close()
            require(self.proc.wait(timeout=30) == 0, "serve exit")
            require(self.queue.get(timeout=30) == b"", "extra reply")

    def stop(self):
        if self.proc is not None and self.proc.poll() is None:
            self.proc.kill()
            self.proc.wait(timeout=30)


def summarize(out, checks):
    events = [json.loads(line) for line in (out/"events.jsonl").read_text("utf-8").splitlines()]
    columns = ("mode phase wall_ms elapsed_us version state value verified reused_packages "
               "functions compiled memory_hits cache_hits tests workers wait_us code").split()
    groups = {}
    with (out/"timings.csv").open("x", newline="", encoding="utf-8") as stream:
        writer = csv.DictWriter(stream, fieldnames=columns, extrasaction="ignore")
        writer.writeheader()
        for event in events:
            row = {**event["reply"], "mode": event["mode"], "phase": event["phase"],
                   "wall_ms": event["wall_ms"]}
            writer.writerow(row)
            groups.setdefault((row["mode"], row["phase"]), []).append(row)
    summary = []
    for (mode, phase), rows in groups.items():
        x = sorted(r["wall_ms"] for r in rows)
        item = dict(mode=mode, phase=phase, n=len(x), median_ms=round(median(x), 3),
                    p95_ms=round(x[math.ceil(.95*len(x))-1], 3), min_ms=round(x[0], 3),
                    max_ms=round(x[-1], 3))
        for k in ("elapsed_us", "verified", "compiled", "memory_hits", "cache_hits"):
            vals = [r[k] for r in rows if k in r]
            item["median_"+k] = median(vals) if vals else None
        summary.append(item)
    with (out/"summary.csv").open("x", newline="", encoding="utf-8") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(summary[0]))
        writer.writeheader()
        writer.writerows(summary)
    save(out/"verification.json", dict(total_replies=len(events), **checks))


def measure(root, exe, small=False):
    version = subprocess.check_output([str(exe), "--version"], text=True).strip()
    require(version in ["Deep 0.4.1","Deep 0.5.0","Deep 0.6.0","Deep 0.7.0"], version)
    old = version == "Deep 0.4.1"
    leaves, items, replays, local, broad = (4, 40, 1, 4, 1) if small else (128, 800, 5, 20, 3)
    modes = ["default", "plain"] if old else ["default", "disk", "serve", "serve_disk"]
    if small and not old:
        modes.append("plain")
    root.mkdir(parents=True, exist_ok=False)
    out = root/"results"
    out.mkdir()
    print(version, root, flush=True)
    meta = model.generate(root/"initial", leaves, items)
    meta.update(compiler=version, exe_sha256=hashlib.sha256(exe.read_bytes()).hexdigest(),
                cpu=platform.processor(), logical_cpu=os.cpu_count(), os=platform.platform(),
                python=platform.python_version(), replays=replays, local_pairs=local,
                global_pairs=broad, groups=modes)
    save(out/"model.json", meta)
    graph = model.graph(leaves)
    states = {}
    checks = dict(full_receipts=0, equal_state_comparisons=0, restorations=0,
                  failed_edits_unchanged=0, independent_audits=0)

    def validate(reply, tag, name=None, delta=0):
        expected = model.values({name: delta} if delta else {}, leaves, items)
        require(reply["version"] == tag and reply["values"] == expected and
                reply["value"] == expected[model.ROOT], (tag, "oracle mismatch"))
        affected = set(graph) if (name is None or reply.get("evidence_match")) else {name.split(".")[0]}
        for package, deps in graph.items():
            if affected.intersection(deps):
                affected.add(package)
        require(set(reply["validated"]) == affected and reply["verified"] == len(affected)
                and reply["reused_packages"] == len(graph)-len(affected), (tag, "closure"))
        require(reply["tests"] == len(affected) and reply["proof"] == "not_proven"
                and reply["observed"] == reply["sites"], (tag, "test coverage"))
        require(reply["compiled"] + reply["cache_hits"] + reply["memory_hits"] ==
                reply["functions"], (tag, "function count"))
        if len(affected) == len(graph):
            require(reply["functions"] == meta["functions"] + meta["package_edges"], tag)
        if tag in states:
            require(states[tag] == reply["state"], (tag, "unequal receipts"))
            checks["equal_state_comparisons"] += 1
        states[tag] = reply["state"]
        if delta:
            require(states[tag] != states["v0"], tag)
        else:
            require(states[tag] == states["v0"], tag)
        checks["full_receipts"] += 1

    def status(reply, tag):
        require(reply["version"] == tag and reply["state"] == states[tag] and
                reply["value"] == meta["root_value"], (tag, "unexpected HEAD"))

    first = Client(root, exe, "default", "initial")
    validate(first.ask("init", "init", "v0"), "v0")
    print("Published baseline", flush=True)
    for i in range(replays):
        for op in (("run", "rebuild") if i % 2 == 0 else ("rebuild", "run")):
            validate(first.ask(op, op), "v0")
    print("Replayed baseline", flush=True)
    # Each arm starts with identical source, evidence, version label and files.
    for mode in modes:
        shutil.copytree(root/"initial"/".deep-work", root/mode/".deep-work")
    for mode in ("disk", "serve_disk"):
        if mode not in modes:
            continue
        # Prime once in a fresh process before measuring either disk group.
        disk = Client(root, exe, mode, mode, cold=True)
        validate(disk.ask("disk_prime", "run"), "v0")
        if mode == "disk":
            for _ in range(replays):
                validate(disk.ask("run", "run"), "v0")
        print("Primed", mode, flush=True)
    clients = [Client(root, exe, mode, mode) for mode in modes]
    head = "v0"
    try:
        for client in reversed(clients):
            status(client.ask("start", "status"), head)
        rounds = [("warmup", model.target(30), 641)]
        rounds += [("local", model.target(i), 200+i) for i in range(local)]
        rounds += [("global", model.GLOBAL, 20+i) for i in range(broad)]
        for i, (phase, name, delta) in enumerate(rounds):
            if i == 1+local//2:
                (root/"wrong.body").write_bytes(model.body(name, -1).encode("ascii"))
                for client in clients:
                    before = (root/client.dir/".deep-work"/"HEAD").read_bytes()
                    fail = client.ask("reject", "patch", head, "bad", name,
                                      "wrong.body", error="E_ENSURES")
                    require(fail["package"] == "shop000", fail)
                    status(client.ask("after_reject", "status"), head)
                    require((root/client.dir/".deep-work"/"HEAD").read_bytes() == before,
                            "rejected candidate changed HEAD")
                    checks["failed_edits_unchanged"] += 1
            path = f"edit{i}.body"
            (root/path).write_bytes(model.body(name, delta).encode("ascii"))
            tag, restored = f"p{i}", f"r{i}"
            # Rotate the first client for each edit. Timings omit body creation,
            # response decoding, reference calculations, copies and barriers.
            k = i % len(clients)
            for client in clients[k:] + clients[:k]:
                edit = client.ask(phase+"_edit", "patch", head, tag, name, path)
                validate(edit, tag, name, delta)
                undo = client.ask(phase+"_undo", "rollback", tag, restored, "v0", name)
                validate(undo, restored, name)
                checks["restorations"] += 1
            head = restored
            if phase != "local" or i % 5 == 0:
                print("Completed", phase, i, flush=True)
        for client in clients:
            client.close()
            # Reopen in a fresh controller. No resident workers can influence audit.
            cold = Client(root, exe, client.mode, client.dir, cold=True)
            final = cold.ask("audit", "audit")
            validate(final, head)
            require(final["evidence_match"] and final["cache_hits"] == 0, "audit")
            checks["independent_audits"] += 1
            past = cold.ask("historical", "audit", "p1")
            validate(past, "p1", model.target(0), 200)
            require(past["evidence_match"] and past["cache_hits"] == 0, "old audit")
            checks["independent_audits"] += 1
            cold.close()
    finally:
        for client in clients:
            client.stop()
    checks.update(initial_state=states["v0"], final_state=states[head],
                  releases_per_arm=len(states), final_version=head)
    summarize(out, checks)
    print("Results", out, checks, flush=True)


def compare(baseline, current):
    """Check the same revisions across compiler builds without reusing their stores."""
    def load(folder):
        info = json.loads((folder/"model.json").read_text(encoding="utf-8"))
        receipts, by_label = 0, {}
        states = {}
        for raw in (folder/"events.jsonl").read_text(encoding="utf-8").splitlines():
            r = json.loads(raw)["reply"]
            if not r["ok"] or "values" not in r:
                continue
            label = r["version"]
            require(states.setdefault(label, r["state"]) == r["state"], label)
            require(by_label.setdefault(label, r["values"]) == r["values"], label)
            receipts += 1
        require(len(by_label) == 3+2*(info["local_pairs"]+info["global_pairs"]), folder)
        require(all(s == states["v0"] for k, s in states.items() if k.startswith("r")), folder)
        return info, by_label, receipts
    before, first, n = load(baseline)
    after, second, m = load(current)
    require(before["source_sha256"] == after["source_sha256"], "different sources")
    require(first == second, "the package values differ between compiler versions")
    print(f'{before["compiler"]} ({n} replies) vs {after["compiler"]} ({m} replies): '
          f'{len(first)} versions x {after["packages"]} package values match.')


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, nargs="?", help="fresh output and scratch directory")
    parser.add_argument("--compare", nargs=2, type=Path, metavar=("OLD", "NEW"),
                        help="check two archived results directories offline")
    parser.add_argument("--exe", type=Path, default=Path(__file__).resolve().parents[1]/"deep.exe")
    parser.add_argument("--small", action="store_true", help="run 4 shops for a quick check")
    opts = parser.parse_args()
    if opts.compare:
        compare(*opts.compare)
    elif opts.directory is None:
        parser.error("specify a new directory or --compare OLD NEW")
    else:
        measure(opts.directory.resolve(), opts.exe.resolve(), opts.small)
