"""Replay eight identical edits through four Deep 0.7.0 workflows, or recount a trace."""
import argparse
import csv
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

import tiktoken

if __package__:
    from . import mega_gen as model
else:
    import mega_gen as model


HERE = Path(__file__).resolve().parents[1]
MODES = {"show-replace": ("show", "replace"),
         "show-patch": ("show", "patch"),
         "body-patch": ("body", "patch"),
         "body-batch": ("body", "batch")}
STEPS = 8
MODULE = "shop000.book00"
FILE = "book00.deep"
PLAN = "edits.plan"
PREFIX = ["deep.exe", "--compact", "ws"]
KINDS = ("command", "candidate", "plan", "read_reply", "write_reply")


def require(ok, what):
    if not ok:
        raise ValueError(what)


def patch_path(step):
    return f"line{step - 1:03d}.body"


def invoke(exe, wd, args):
    proc = subprocess.run([str(exe)] + PREFIX[1:] + args, cwd=wd, capture_output=True,
                          timeout=180, text=True, encoding="utf-8")
    require(proc.returncode == 0, (args, proc.stdout[:400], proc.stderr[:400]))
    require(not proc.stderr and proc.stdout.count("\n") == 1 and proc.stdout.endswith("\n"),
            ("expected one JSON line", args))
    return proc.stdout


def scenario(mode, exchange):
    """Validate both live and archived messages, including reads and cumulative edits."""
    read, write = MODES[mode]
    edits, states, base = {}, [], None
    batch = write == "batch"

    def send(args, candidate=None, parts=None):
        exchange(mode, step, "command", " ".join(PREFIX + args) + "\n")
        if parts is not None:
            plan = "".join(f"{name} {patch_path(i)}\n"
                           for i, name in enumerate(parts, 1))
            exchange(mode, step, "plan", plan)
            for i, (name, delta) in enumerate(parts.items(), 1):
                exchange(mode, i, "candidate", model.body(name, delta))
        elif candidate is not None:
            exchange(mode, step, "candidate", candidate)
        kind = "read_reply" if candidate is None and parts is None else "write_reply"
        reply = json.loads(exchange(mode, step, kind, None))
        require(reply.get("ok") is True, (args, "rejected"))
        return reply

    for step in range(1, STEPS+1):
        name = model.target(step-1)
        before = model.module(name, edits)
        original = model.body(name)
        reading = send([read, "repo", MODULE if read == "show" else name])
        if base is None:
            base = reading["version"]
            require(re.fullmatch(r"[A-Za-z0-9_.-]+", base), "invalid initial version")
        require(reading["version"] == base, ("unexpected HEAD", mode, step))
        if read == "show":
            require(reading["module"] == MODULE and reading["source"] == before,
                    ("wrong module", mode, step))
        else:
            require(reading["function"] == name and reading["body"] == original,
                    ("wrong body", mode, step))
        delta = 49 + 37*(step-1)
        edits[name] = delta
        body = model.body(name, delta)
        after = model.module(name, edits)
        require(before.count(original) == 1 and before.replace(original, body) == after,
                ("edits disagree", mode, step))
        # No write until all eight bodies have been read from one common base.
        if batch and step < STEPS:
            continue
        version = f"tok{step}"
        if batch:
            result = send([write, "repo", base, version, PLAN], parts=edits)
            require(result["edits"] == STEPS, "incomplete batch")
        else:
            result = send([write, "repo", base, version, MODULE if write == "replace" else name, FILE],
                          after if write == "replace" else body)
        expected = model.expected(edits)
        require(result["version"] == version and result["value"] == expected,
                ("wrong release", mode, step, version, expected, result))
        require(result["packages"] == len(model.graph()), ("wrong workspace size", mode, step))
        require(result["verified"] == 4 and result["reused_packages"] == 150 and
                result["proof"] == "not_proven" and not result["rebased"],
                ("unexpected validation scope", mode, step))
        state = result["state"]
        require(re.fullmatch("[0-9a-f]{64}", state), ("bad state", mode, step))
        states.append(dict(step=step, base=base, version=version,
                           function="|".join(edits) if batch else name,
                           delta="|".join(map(str, edits.values())) if batch else delta,
                           value=result["value"], expected=expected, state=state,
                           module_sha256=hashlib.sha256(after.encode()).hexdigest()))
        base = version
    require(len({r["state"] for r in states}) == (1 if batch else STEPS), "state did not change")
    return states


def execute(exe, repo, scratch, messages):
    exe, repo, scratch = exe.resolve(), repo.resolve(), scratch.resolve()
    require(repo.is_dir() and (repo/"deep.ws").is_file(), "expected initialized mega workspace")
    require(scratch != repo and repo not in scratch.parents, "scratch must be outside the workspace")
    require((repo/"packages"/"shop127"/"book09.deep").is_file(), "use the default full workload")
    version = subprocess.check_output([str(exe), "--version"], text=True).strip()
    require(version == "Deep 0.7.0", version)
    scratch.mkdir(parents=True, exist_ok=True)
    initial = None
    for mode in MODES:
        with tempfile.TemporaryDirectory(prefix="token-", dir=scratch) as tmp:
            wd = Path(tmp)
            shutil.copytree(repo, wd/"repo")
            # Preflight and all post-run inspections are outside the token budget.
            before = json.loads(invoke(exe, wd, ["status", "repo"]))
            require(before["ok"] and before["value"] == model.expected() and
                    before["packages"] == len(model.graph()), "incorrect initial workspace")
            if initial is None:
                initial = (before["version"], before["state"])
            require(initial == (before["version"], before["state"]), "unequal starting points")
            args = None

            def transmit(name, step, kind, text):
                nonlocal args
                if kind == "command":
                    args = text.split()[len(PREFIX):]
                elif kind == "plan":
                    (wd/PLAN).write_bytes(text.encode())
                elif kind == "candidate":
                    path = patch_path(step) if name == "body-batch" else FILE
                    (wd/path).write_bytes(text.encode())
                else:
                    text = invoke(exe, wd, args)
                messages.append(dict(mode=name, step=step, kind=kind, text=text))
                return text

            states = scenario(mode, transmit)
            # These offline reads verify all historical bytes after the measured session.
            history = json.loads(invoke(exe, wd, ["log", "repo"]))["history"]
            require([r["version"] for r in reversed(history)] ==
                    [before["version"]] + [r["version"] for r in states],
                    ("wrong publication count or history", mode))
            require([r["state"] for r in reversed(history)] ==
                    [before["state"]] + [r["state"] for r in states],
                    ("wrong published states", mode))
            for row in states:
                args = ["show", "repo", MODULE, row["version"]]
                snapshot = json.loads(invoke(exe, wd, args))
                require(snapshot["module"] == MODULE and snapshot["version"] == row["version"] and
                        snapshot["ok"] and
                        hashlib.sha256(snapshot["source"].encode()).hexdigest() == row["module_sha256"],
                        ("historical source mismatch", mode, row["version"]))


def audit(messages):
    stream = iter(messages)
    rows, reference = [], None

    def consume(mode, step, kind, expected):
        row = next(stream)
        require((row["mode"], row["step"], row["kind"]) == (mode, step, kind),
                ("misordered record", mode, step, kind))
        require(expected is None or row["text"] == expected, ("message mismatch", mode, step, kind))
        return row["text"]

    for mode in MODES:
        states = scenario(mode, consume)
        if reference is None:
            reference = states
        if mode == "body-batch":
            require(states[0]["base"] == reference[0]["base"], "batch starts at another version")
            for key in ("step", "version", "value", "expected", "state", "module_sha256"):
                require(states[0][key] == reference[-1][key], ("batch differs at final state", key))
        else:
            require(states == reference, ("state mismatch", mode))
        rows.extend(dict(mode=mode, **row) for row in states)
    require(next(stream, None) is None, "unexpected extra messages")
    return rows


def count(messages):
    rows = []
    for encoding in ("o200k_base", "cl100k_base"):
        tokenizer = tiktoken.get_encoding(encoding)
        baseline = None
        for mode in MODES:
            counts = dict.fromkeys(KINDS, 0)
            for record in messages:
                if record["mode"] == mode:
                    counts[record["kind"]] += len(tokenizer.encode_ordinary(record["text"]))
            total = sum(counts.values())
            if baseline is None:
                baseline = total
            rows.append(dict(encoding=encoding, mode=mode, steps=STEPS,
                             releases=1 if mode == "body-batch" else STEPS, **counts, total=total,
                             saved=baseline-total, saved_pct=round(100*(baseline-total)/baseline, 4)))
    return rows


def table(path, rows):
    with path.open("x", newline="", encoding="utf-8") as f:
        writer = csv.DictWriter(f, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--repo", type=Path, help="initialized default project, never modified")
    source.add_argument("--recount", type=Path, help="audit and retokenize a messages.jsonl file")
    parser.add_argument("--out", type=Path, required=True, help="new result directory")
    parser.add_argument("--exe", type=Path, default=HERE/"deep.exe")
    parser.add_argument("--scratch", type=Path, help="temporary copies, default next to results")
    opts = parser.parse_args()
    require(not opts.out.exists(), "supply a fresh output directory")
    if opts.recount:
        with opts.recount.open(encoding="utf-8") as f:
            messages = [json.loads(line) for line in f]
    else:
        messages = []
        require(opts.repo.resolve() not in opts.out.resolve().parents, "write results outside project")
        execute(opts.exe, opts.repo, opts.scratch or opts.out.parent, messages)
    states, totals = audit(messages), count(messages)
    opts.out.mkdir(parents=True)
    if not opts.recount:
        with (opts.out/"messages.jsonl").open("x", encoding="utf-8", newline="\n") as f:
            for row in messages:
                print(json.dumps(row, separators=(",", ":")), file=f)
    table(opts.out/"states.csv", states)
    table(opts.out/"tokens.csv", totals)
    for row in totals:
        print(*row.values())


if __name__ == "__main__":
    main()
