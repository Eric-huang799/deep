"""Verify the identity and consistency of the shipped 0.12.0 measurements offline."""
import hashlib
import json
import re
import subprocess
from pathlib import Path

root = Path(__file__).resolve().parents[1]
data = root / "measurements"

# Earlier measurements are kept as historical evidence only. They were
# recorded on their own executables, not on this build.
ARCHIVED_070 = "209cd2da8c9c4afe3ea7074e5998c48f0ff88edda627e5afc7d11adc7a66ae45"
ARCHIVED_080 = "e47ab02832b8cc7b5a32cb621edd06cdeab64ec256ec22d020c0935eeedacd21"
ARCHIVED_090 = "953b3a9c7e8aa5165b51360c06f552dfdad1af7c14d0c03dda4f406f3a619709"
ARCHIVED_100 = "ae2d2aed034268ead294e4860041d65a3e175aeb23d0a69d606b48820f25bc5b"
ARCHIVED_110 = "71e85f8d2a59fc28e239cbeb82146d4d3b428c4ffc68b6cf1ba7c18e952a1316"


def load(name):
    return json.loads((data / name).read_text(encoding="utf-8-sig"))


def digest(file):
    return hashlib.sha256(file.read_bytes()).hexdigest()


def check(condition, name):
    if not condition:
        raise ValueError(name)


def legacy_check(legacy, executable, label, old_state=None):
    check(legacy["old_exe_sha256"] == executable, label + " executable")
    check(legacy["old_state"] == legacy["status_state"] == legacy["old_audit_state"]
          and legacy["upgraded_state"] == legacy["new_run_state"]
          and legacy["refused_patch"] == legacy["new_audit_old_version"] == "E_POLICY"
          and legacy["old_binary_on_upgraded_repo"] == "E_INTEGRITY",
          label + " upgrade compatibility")
    if old_state is not None:
        check(legacy["old_state"] == old_state, label + " old state")


def main():
    sha = digest(root / "deep.exe")
    records = load("records/summary.json")
    check(records["exe_sha256"] == sha, "records executable")
    check(records["values"] == {"v0": 3375, "v1": 3563, "v2": 3563, "v3": 3375}, "record values")
    check(records["verified"] == {"init": 6, "patch": 4, "merge": 2, "rollback": 4}, "validated packages")
    check(records["reused_packages"] == {"patch": 2, "merge": 4, "rollback": 2}, "reused packages")
    states = records["states"]
    check(len({states["v0"], states["v1"], states["v2"], states["v3"]}) == 4
          and states["v3"] == states["imported"], "state identity")
    check(states["v0"] == "dcf7cb5c0e304923b3a7cb40ac6790f73ccbafaceabb1b3a2350da69e77173e8"
          and states["v3"] == "2fdabe3edd7a4faf259e2f491ef5716c57e2d81803d5af8de0f0da659ef09caa",
          "record states")
    outputs = records["outputs"]
    check(outputs["stock"]["item"] == {"sku": "WIDGET", "count": 3, "unit": 1250}, "item record")
    check(outputs["stock"]["problem"] == {"code": 1, "message": "invalid number"}, "problem record")
    check(outputs["billing"]["quote"] == {"gross": 3750, "reserve": 375}, "quote record")
    check(outputs["orders"]["error"] == {"code": 1, "message": "invalid number"}, "copied error record")
    check(outputs["orders2"]["order"]["tier"] == "preferred"
          and outputs["desk"]["order"]["tier"] == "preferred", "merged tier")
    check(outputs["orders"]["order"]["available"] == 3375
          and outputs["desk"]["order"]["available"] == 3375, "root value")
    check(sorted(outputs["stock"]) == ["item", "ledger", "problem"]
          and sorted(outputs["orders"]) == ["error", "order"]
          and sorted(outputs["billing"]) == ["quote"]
          and sorted(outputs["orders2"]) == ["order"]
          and sorted(outputs["desk"]) == ["order"], "declared outputs")
    lock = root / "examples/warehouse-ws/deep.ws.lock"
    check(records["example_lock_sha256"] == digest(lock) == records["workspace_lock_sha256"],
          "workspace lock")
    legacy = records["legacy_0_7_0"]
    legacy_check(legacy, ARCHIVED_070, "legacy 0.7.0", "8c84c7eb77f76919b42864027474e59a88f89dc8c9f81274062b354ed543d76a")
    legacy080 = records["legacy_0_8_0"]
    legacy_check(legacy080, ARCHIVED_080, "legacy 0.8.0", "b02b5c86fd072f581aa1af63b770a83de51d0d7e72b09bdb640844d703bdd3e5")
    # A 0.8.0 workspace upgraded by 0.9.0 has the same state as a fresh
    # 0.9.0 init of the same sources: evidence no longer names the compiler.
    check(legacy080["upgraded_state"] == states["v0"], "upgrade equals fresh init")
    same = records["same_format"]
    check(same["other_exe_sha256"] == ARCHIVED_110 and same["mutual_audit"] is True
          and same["state"] == states["v0"] and same["evidence_format"] == 1,
          "same evidence format mutual audit with 0.11.0")
    for build in ["release", "debug"]:
        log = (data / (build + "-tests.txt")).read_text(encoding="utf-8-sig")
        total = sum(map(int, re.findall(r"test result: ok\. (\d+) passed", log)))
        check(total == 167 and "FAILED" not in log, build + " tests")
    agent = load("agent/summary.json")
    check(agent["exe_sha256"] == sha, "agent bench executable")
    for name in ["guarantees", "status", "context", "body", "evidence",
                 "run_selected", "invoke", "try_patch", "patch", "init"]:
        op = agent["ops"].get(name)
        check(op is not None and op["median_ms"] > 0 and op["bytes"] > 0
              and op["reps"] >= 3, "agent op " + name)
    check(agent["session"]["median_ms_per_line"] > 0
          and agent["session"]["median_bytes_per_line"] > 0
          and agent["session"]["lines_per_run"] == 5, "agent session")
    guarantees = subprocess.run(
        [str(root / "deep.exe"), "--compact", "guarantees"],
        capture_output=True, text=True, encoding="utf-8",
    )
    check(guarantees.returncode == 0
          and '"network":false' in guarantees.stdout
          and '"telemetry":false' in guarantees.stdout
          and '"content_refusal":false' in guarantees.stdout
          and '"eval":false' in guarantees.stdout
          and '"plugins":false' in guarantees.stdout
          and '"ffi":false' in guarantees.stdout
          and '"shell":false' in guarantees.stdout
          and '"code_from_data":false' in guarantees.stdout,
          "guarantees command")
    # Archived 0.7.0 measurements must still describe the 0.7.0 binary.
    check(load("hot070/model.json")["exe_sha256"] == ARCHIVED_070, "archived model")
    check(load("proof.json")["binary"] == ARCHIVED_070, "archived proof")
    check(load("structured/summary.json")["exe_sha256"] == ARCHIVED_070, "archived structured")
    check(load("server.json")["exe_sha256"] == ARCHIVED_070, "archived server")
    print(json.dumps(dict(
        ok=True,
        exe_sha256=sha,
        lock_sha256=records["workspace_lock_sha256"],
        release_and_debug_each=167,
        verified_packages=records["verified"],
        record_states=states,
        legacy_0_7_0=legacy["old_state"],
        legacy_0_8_0=legacy080["old_state"],
        upgraded_0_8_state=legacy080["upgraded_state"],
        same_format_0_11_0=same["state"],
        agent_status_ms=agent["ops"]["status"]["median_ms"],
        agent_patch_ms=agent["ops"]["patch"]["median_ms"],
        agent_session_ms_per_line=agent["session"]["median_ms_per_line"],
    )))


if __name__ == "__main__":
    main()
