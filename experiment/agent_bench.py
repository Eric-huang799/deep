#!/usr/bin/env python3
"""Agent-loop latency and payload sizes for Deep 0.12.0.

A DSH tool call is usually a fresh process whose stdout becomes the next token
context. This script therefore times complete process invocations (startup,
work, stdout, exit) and reports the stdout bytes that the harness would read.
A warm `ws serve` session is measured separately because it avoids both the
process start and recompilation.

Nothing here is a throughput benchmark: the program is small and each result
is a single observation of the tool round trip. Run with `--exe` to compare
binaries on the same machine.
"""
import argparse
import hashlib
import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EXAMPLE = ROOT / "examples" / "warehouse-ws"


def sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def invoke(exe: Path, cwd: Path, args, stdin=None):
    start = time.perf_counter()
    completed = subprocess.run(
        [str(exe), *args], cwd=cwd, input=stdin, capture_output=True
    )
    elapsed = (time.perf_counter() - start) * 1000.0
    out = completed.stdout.decode("utf-8", errors="replace")
    if completed.returncode != 0:
        raise RuntimeError(f"{' '.join(args)} failed: {out}")
    return elapsed, out


def prepare(work: Path) -> Path:
    directory = work / "workspace"
    shutil.copytree(EXAMPLE, directory)
    return directory


def timed(exe: Path, work: Path, args, reps: int, setup=None):
    """Each rep runs on a prepared workspace; setup is copied in when given."""
    times = []
    sizes = []
    for _ in range(reps):
        run_dir = work / f"run-{len(times)}-{time.monotonic_ns()}"
        if setup is None:
            shutil.copytree(work / "workspace", run_dir)
        else:
            setup(run_dir)
        elapsed, out = invoke(exe, run_dir, args)
        # Remove the per-rep copy so later reps start from the same inputs.
        shutil.rmtree(run_dir, ignore_errors=True)
        times.append(round(elapsed, 3))
        sizes.append(len(out.encode("utf-8")))
    return times, sizes


def median(times):
    return round(statistics.median(times), 3)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--exe", default=str(ROOT / "deep.exe"))
    parser.add_argument("--output", default=str(ROOT / "measurements" / "agent" / "summary.json"))
    parser.add_argument("--reps", type=int, default=7)
    parser.add_argument("--session-reps", type=int, default=5)
    args = parser.parse_args()
    exe = Path(args.exe).resolve()
    reps = args.reps
    session_reps = args.session_reps

    work = Path(tempfile.mkdtemp(prefix="deep-agent-bench-"))
    try:
        workspace = prepare(work)
        base = workspace
        # Initialize once so read-only operations run on a real record.
        invoke(exe, base, ["--compact", "ws", "init", ".", "v0"])

        def fresh(label, command, copies=None):
            if copies is None:
                # Read-only on the initialized workspace.
                times, bytes_ = timed(exe, work, command, reps, setup=lambda d: shutil.copytree(base, d))
            else:
                setup = copies
                times, bytes_ = timed(exe, work, command, reps, setup=setup)
            return label, {
                "median_ms": median(times),
                "min_ms": min(times),
                "max_ms": max(times),
                "bytes": statistics.median(bytes_),
                "reps": reps,
            }

        def initialized(d):
            shutil.copytree(EXAMPLE, d)
            _, out = invoke(exe, d, ["--compact", "ws", "init", ".", "v0"])
            assert '"ok":true' in out, out

        operations = dict(
            [
                fresh("guarantees", ["--compact", "guarantees"]),
                fresh(
                    "status",
                    ["--compact", "ws", "status", "."],
                ),
                fresh(
                    "context",
                    ["--compact", "ws", "context", ".", "billing.app.quote"],
                ),
                fresh(
                    "body",
                    ["--compact", "ws", "body", ".", "billing.app.quote"],
                ),
                fresh(
                    "evidence",
                    ["--compact", "ws", "evidence", ".", "billing"],
                ),
                fresh(
                    "run_selected",
                    ["--compact", "--select", "billing", "ws", "run", ".", "v0"],
                ),
                fresh(
                    "invoke",
                    [
                        "--compact",
                        "ws",
                        "invoke",
                        ".",
                        "v0",
                        "stock.app.parse",
                        "text:bolt|4|275",
                    ],
                ),
                fresh(
                    "try_patch",
                    [
                        "--compact",
                        "ws",
                        "try-patch",
                        ".",
                        "v0",
                        "billing.app.quote",
                        "reduced.body",
                    ],
                    copies=initialized,
                ),
                fresh(
                    "patch",
                    [
                        "--compact",
                        "ws",
                        "patch",
                        ".",
                        "v0",
                        "v1",
                        "billing.app.quote",
                        "reduced.body",
                    ],
                    copies=initialized,
                ),
                fresh(
                    "init",
                    ["--compact", "ws", "init", ".", "v0"],
                    copies=lambda d: shutil.copytree(EXAMPLE, d),
                ),
            ]
        )

        # One warm serve process: per-line --select and no process startup.
        lines = [
            "--compact --select billing status",
            "--compact --select billing context billing.app.quote",
            "--compact --select billing body billing.app.quote",
            "--compact --select billing evidence billing",
            "--compact --select billing run v0",
        ]
        session_times = []
        session_bytes = []
        for _ in range(session_reps):
            run_dir = work / f"serve-{time.monotonic_ns()}"
            shutil.copytree(base, run_dir)
            start = time.perf_counter()
            completed = subprocess.run(
                [str(exe), "--compact", "ws", "serve", "."],
                cwd=run_dir,
                input=("\n".join(lines) + "\nquit\n").encode(),
                capture_output=True,
            )
            total = (time.perf_counter() - start) * 1000.0
            out = completed.stdout.decode("utf-8", errors="replace")
            if completed.returncode != 0:
                raise RuntimeError(out)
            replies = [line for line in out.splitlines() if line.strip()]
            assert len(replies) == len(lines) + 1, out
            assert '"ok":true' in replies[0], out
            # Subtract the fixed startup by comparing with the same line set
            # measured one process per call on a copied initialized workspace.
            session_times.append(round(total / len(lines), 3))
            session_bytes.append(round(sum(len(r) for r in replies[:-1]) / len(lines)))
            shutil.rmtree(run_dir, ignore_errors=True)

        fresh_lines = [
            ["--compact", "--select", "billing", "ws", "status", "."],
            [
                "--compact",
                "--select",
                "billing",
                "ws",
                "context",
                ".",
                "billing.app.quote",
            ],
            [
                "--compact",
                "--select",
                "billing",
                "ws",
                "body",
                ".",
                "billing.app.quote",
            ],
            ["--compact", "--select", "billing", "ws", "evidence", ".", "billing"],
            ["--compact", "--select", "billing", "ws", "run", ".", "v0"],
        ]
        fresh_times = []
        for command in fresh_lines:
            times, _ = timed(
                exe,
                work,
                command,
                reps,
                setup=lambda d: shutil.copytree(base, d),
            )
            fresh_times.append(median(times))

        summary = {
            "exe_sha256": sha(exe),
            "platform": platform.platform(),
            "python": platform.python_version(),
            "method": "fresh process per call; timings include startup, work, stdout and exit",
            "ops": operations,
            "session": {
                "lines_per_run": len(lines),
                "runs": session_reps,
                "median_ms_per_line": median(session_times),
                "min_ms_per_line": min(session_times),
                "max_ms_per_line": max(session_times),
                "median_bytes_per_line": statistics.median(session_bytes),
                "fresh_process_median_ms_per_line": round(
                    sum(fresh_times) / len(fresh_times), 3
                ),
                "fresh_process_lines": len(fresh_lines),
                "line_labels": ["status", "context", "body", "evidence", "run"],
            },
        }
        target = Path(args.output)
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(json.dumps(summary, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        print(json.dumps({"ok": True, "output": str(target), "exe_sha256": summary["exe_sha256"]}))
        return 0
    finally:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
