"""Verify versioned record ports, Text outputs and receipt projection.

Runs the shipped ``examples/warehouse-ws`` demo end to end against one
executable, checks every receipt and the HEAD movement on rejection, exports
the restored release into a new workspace, checks ``--select`` projection, and
optionally upgrades workspaces created by 0.7.0 and 0.8.0 binaries.
"""
import argparse
import hashlib
import json
import platform
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def run(exe: Path, cwd: Path, args, expect_ok=True):
    started = time.perf_counter()
    proc = subprocess.run(
        [str(exe), *args],
        cwd=cwd,
        capture_output=True,
        text=True,
        encoding="utf-8",
    )
    elapsed = round((time.perf_counter() - started) * 1000, 3)
    lines = [line for line in proc.stdout.splitlines() if line.strip()]
    if len(lines) != 1:
        raise AssertionError(f"{args} produced {len(lines)} lines: {proc.stdout!r} {proc.stderr!r}")
    reply = json.loads(lines[0])
    if bool(proc.returncode == 0) != expect_ok or bool(reply.get("ok")) != expect_ok:
        raise AssertionError(f"{args} unexpected result: {reply}")
    if proc.stderr.strip():
        raise AssertionError(f"{args} wrote stderr: {proc.stderr}")
    return reply, elapsed, proc.returncode


def head(cwd: Path) -> str:
    return (cwd / ".deep-work" / "HEAD").read_text(encoding="utf-8")


def legacy_upgrade(exe, old, source, tmp, name, patch=None):
    """Create a workspace with an older release, then upgrade it with exe."""
    directory = tmp / name
    shutil.copytree(source, directory)
    first, _, _ = run(old, directory, ["--compact", "ws", "init", ".", "v0"])
    before = head(directory)
    # The upgraded repository is not readable by the old binary; keep a copy.
    original = tmp / (name + "-original")
    shutil.copytree(directory, original)
    status, _, _ = run(exe, directory, ["--compact", "ws", "status", ".", "v0"])
    assert status["state"] == first["state"] and status["outputs"] == first["outputs"]
    refused = None
    if patch is not None:
        refused, _, _ = run(
            exe, directory, ["--compact", "ws", "patch", ".", "v0", "v1"] + patch,
            expect_ok=False,
        )
        assert refused["code"] == "E_POLICY"
        assert head(directory) == before, "refused legacy edit moved HEAD"
    upgraded, upgrade_ms, _ = run(
        exe, directory, ["--compact", "ws", "upgrade", ".", "v0", "v1"]
    )
    assert upgraded["value"] == first["value"]
    assert upgraded["outputs"] == first["outputs"]
    new_run, _, _ = run(exe, directory, ["--compact", "ws", "run", ".", "v1"])
    assert new_run["state"] == upgraded["state"]
    old_audit, _, _ = run(old, original, ["--compact", "ws", "audit", ".", "v0"])
    assert old_audit["state"] == first["state"]
    old_on_new, _, _ = run(
        old, directory, ["--compact", "ws", "status", ".", "v1"], expect_ok=False
    )
    assert old_on_new["code"] == "E_INTEGRITY"
    new_old, _, _ = run(
        exe, directory, ["--compact", "ws", "audit", ".", "v0"], expect_ok=False
    )
    assert new_old["code"] == "E_POLICY"
    return {
        "old_exe_sha256": digest(old),
        "old_state": first["state"],
        "status_state": status["state"],
        "refused_patch": refused["code"] if refused else None,
        "upgraded_state": upgraded["state"],
        "upgrade_ms": upgrade_ms,
        "new_run_state": new_run["state"],
        "old_audit_state": old_audit["state"],
        "new_audit_old_version": new_old["code"],
        "old_binary_on_upgraded_repo": old_on_new["code"],
    }


def mutual_audit(exe, other, tmp):
    """When both releases share the evidence format, each audits the other."""
    first_dir = tmp / "mutual-first"
    second_dir = tmp / "mutual-second"
    shutil.copytree(ROOT / "examples" / "warehouse-ws", first_dir)
    shutil.copytree(ROOT / "examples" / "warehouse-ws", second_dir)
    created_by_other, _, _ = run(other, first_dir, ["--compact", "ws", "init", ".", "v0"])
    audited_by_exe, _, _ = run(exe, first_dir, ["--compact", "ws", "audit", ".", "v0"])
    assert audited_by_exe["state"] == created_by_other["state"]
    assert audited_by_exe["evidence_match"] is True
    created_by_exe, _, _ = run(exe, second_dir, ["--compact", "ws", "init", ".", "v0"])
    audited_by_other, _, _ = run(other, second_dir, ["--compact", "ws", "audit", ".", "v0"])
    assert audited_by_other["state"] == created_by_exe["state"]
    assert audited_by_other["evidence_match"] is True
    return {
        "other_exe_sha256": digest(other),
        "state": created_by_exe["state"],
        "mutual_audit": True,
        "evidence_format": 1,
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--exe", default=str(ROOT / "deep.exe"))
    parser.add_argument("--old-exe", default="")
    parser.add_argument("--old080-exe", default="")
    parser.add_argument("--compat-exe", default="")
    parser.add_argument("--output", default=str(ROOT / "measurements" / "records" / "summary.json"))
    args = parser.parse_args()
    exe = Path(args.exe).resolve()
    old = Path(args.old_exe).resolve() if args.old_exe else None
    old080 = Path(args.old080_exe).resolve() if args.old080_exe else None
    compat = Path(args.compat_exe).resolve() if args.compat_exe else None
    if not exe.is_file():
        raise SystemExit(f"missing executable {exe}")

    tmp = Path(tempfile.mkdtemp(prefix="deep-records-"))
    try:
        project = tmp / "project"
        shutil.copytree(ROOT / "examples" / "warehouse-ws", project)
        receipts = {}

        first, init_ms, _ = run(exe, project, ["--compact", "ws", "init", ".", "v0", "--locked"])
        assert first["value"] == 3375
        assert first["packages"] == 6 and first["verified"] == 6
        assert first["outputs"]["stock"]["item"] == {"sku": "WIDGET", "count": 3, "unit": 1250}
        assert first["outputs"]["stock"]["problem"] == {"code": 1, "message": "invalid number"}
        assert first["outputs"]["stock"]["ledger"] == {"sku": "WIDGET", "quantity": 3}
        assert first["outputs"]["billing"]["quote"] == {"gross": 3750, "reserve": 375}
        assert first["outputs"]["orders"]["order"] == {
            "sku": "WIDGET", "count": 3, "gross": 3750, "reserve": 375, "available": 3375,
        }
        assert first["outputs"]["orders"]["error"] == {"code": 1, "message": "invalid number"}
        assert first["outputs"]["orders2"]["order"]["tier"] == "standard"
        assert first["outputs"]["desk"]["order"]["tier"] == "standard"
        assert first["lock_sha256"]
        receipts["init"] = first

        second, patch_ms, _ = run(
            exe, project, ["--compact", "ws", "patch", ".", "v0", "v1",
                           "billing.app.quote", "reduced.body"]
        )
        assert second["value"] == 3563
        assert second["outputs"]["billing"]["quote"] == {"gross": 3750, "reserve": 187}
        assert second["outputs"]["desk"]["order"]["available"] == 3563
        assert second["outputs"]["desk"]["order"]["tier"] == "standard"
        assert second["verified"] == 4 and second["reused_packages"] == 2
        assert second["state"] != first["state"]
        receipts["patch"] = second

        third, merge_ms, _ = run(
            exe, project, ["--compact", "ws", "merge", ".", "v0", "v2",
                           "orders2.app.order", "tier.body"]
        )
        assert third["value"] == 3563
        assert third["outputs"]["desk"]["order"]["tier"] == "preferred"
        assert third["outputs"]["billing"]["quote"]["reserve"] == 187
        assert third["outputs"]["orders2"]["order"]["tier"] == "preferred"
        assert third["rebased"] is True
        assert third["verified"] == 2 and third["reused_packages"] == 4
        assert third["state"] not in (first["state"], second["state"])
        receipts["merge"] = third

        before = head(project)
        rejected, reject_ms, code = run(
            exe, project, ["--compact", "ws", "patch", ".", "v2", "blocked",
                           "billing.app.quote", "bad.body"],
            expect_ok=False,
        )
        assert code != 0 and rejected["code"] == "E_TEST"
        assert rejected["package"] == "billing" and rejected["context"] == "checks.test_quote"
        assert head(project) == before, "rejected patch moved HEAD"
        receipts["rejected"] = rejected

        restored, rollback_ms, _ = run(
            exe, project, ["--compact", "ws", "rollback", ".", "v2", "v3", "v0",
                           "billing.app.quote"]
        )
        assert restored["value"] == 3375
        assert restored["outputs"]["billing"]["quote"] == {"gross": 3750, "reserve": 375}
        assert restored["outputs"]["desk"]["order"]["tier"] == "preferred"
        assert restored["verified"] == 4 and restored["reused_packages"] == 2
        receipts["rollback"] = restored

        audited, audit_ms, _ = run(exe, project, ["--compact", "ws", "audit", ".", "v3"])
        assert audited["evidence_match"] is True
        assert audited["state"] == restored["state"]
        receipts["audit"] = audited

        # --select projects outputs/values and keeps the state identical.
        invoked, _, _ = run(
            exe, project,
            ["--compact", "ws", "invoke", ".", "v3", "stock.app.parse", "text:bolt|4|275"],
        )
        assert invoked["value"] == {"ok": {"sku": "BOLT", "count": 4, "unit": 275}}
        selected, _, _ = run(
            exe, project, ["--compact", "--select", "billing", "ws", "run", ".", "v3"]
        )
        assert selected["state"] == restored["state"] and selected["value"] == 3375
        assert list(selected["outputs"]) == ["billing"]
        unknown, _, _ = run(
            exe, project, ["--compact", "--select", "missing", "ws", "status", ".", "v3"],
            expect_ok=False,
        )
        assert unknown["code"] == "E_GRAPH"

        again, run_ms, _ = run(exe, project, ["--compact", "ws", "run", ".", "v0"])
        assert again["state"] == first["state"], "historical release changed"
        assert again["outputs"]["orders2"]["order"]["tier"] == "standard"
        receipts["historical"] = again

        snapshot = tmp / "snapshot"
        exported, _, _ = run(exe, project, ["ws", "export", ".", "v3", str(snapshot)])
        assert exported["packages"] == 6 and exported["modules"] == 12
        manifest = (snapshot / "deep.ws").read_text(encoding="utf-8")
        assert "record Invoice@2" in manifest
        imported, _, _ = run(exe, snapshot, ["--compact", "ws", "init", ".", "imported"])
        assert imported["state"] == restored["state"], "export/import changed the state"
        assert imported["outputs"] == restored["outputs"]
        receipts["imported"] = imported

        # The shipped lock covers both the manifest and every package source.
        locked, _, _ = run(exe, project, ["ws", "lock", "."])
        checked, _, _ = run(exe, project, ["ws", "check-lock", "."])
        assert locked["lock_sha256"] == checked["lock_sha256"]
        assert locked["lock_sha256"] == first["lock_sha256"]
        assert digest(ROOT / "examples" / "warehouse-ws" / "deep.ws.lock") == digest(project / "deep.ws.lock")

        legacy = None
        if old is not None:
            legacy = legacy_upgrade(
                exe, old, ROOT / "examples" / "trade", tmp, "legacy",
                ["invoice.app.coupon", str(ROOT / "examples" / "trade" / "coupon.body")],
            )
        legacy080 = None
        if old080 is not None:
            legacy080 = legacy_upgrade(
                exe, old080, ROOT / "examples" / "warehouse-ws", tmp, "legacy080",
                ["billing.app.quote", str(ROOT / "examples" / "warehouse-ws" / "reduced.body")],
            )
        same_format = mutual_audit(exe, compat, tmp) if compat is not None else None

        summary = {
            "exe_sha256": digest(exe),
            "python": platform.python_version(),
            "platform": platform.platform(),
            "example_lock_sha256": digest(ROOT / "examples" / "warehouse-ws" / "deep.ws.lock"),
            "workspace_lock_sha256": locked["lock_sha256"],
            "timings_ms": {
                "init": init_ms,
                "patch": patch_ms,
                "merge": merge_ms,
                "rejected_patch": reject_ms,
                "rollback": rollback_ms,
                "audit": audit_ms,
                "historical_run": run_ms,
            },
            "states": {
                "v0": first["state"],
                "v1": second["state"],
                "v2": third["state"],
                "v3": restored["state"],
                "imported": imported["state"],
            },
            "values": {
                "v0": first["value"],
                "v1": second["value"],
                "v2": third["value"],
                "v3": restored["value"],
            },
            "verified": {
                "init": first["verified"],
                "patch": second["verified"],
                "merge": third["verified"],
                "rollback": restored["verified"],
            },
            "reused_packages": {
                "patch": second["reused_packages"],
                "merge": third["reused_packages"],
                "rollback": restored["reused_packages"],
            },
            "outputs": restored["outputs"],
            "legacy_0_7_0": legacy,
            "legacy_0_8_0": legacy080,
            "same_format": same_format,
        }
        out = Path(args.output)
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(json.dumps(summary, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        print(json.dumps({"ok": True, "output": str(out), "exe_sha256": summary["exe_sha256"]}))
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    try:
        main()
    except AssertionError as error:
        print(f"verification failed: {error}", file=sys.stderr)
        sys.exit(1)
