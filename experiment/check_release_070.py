"""Verify the identity and consistency of the shipped 0.7.0 measurements offline.

This is the archived 0.7.0 checker. It requires the 0.7.0 executable
(deep.exe SHA-256 209cd2da8c9c4afe3ea7074e5998c48f0ff88edda627e5afc7d11adc7a66ae45)
and the 0.7.0 package layout. Run it inside a Deep-0.7.0 snapshot or extract
that snapshot next to this tree before updating deep.exe.
"""
import csv
import hashlib
import json
import re
import statistics
from pathlib import Path

root = Path(__file__).resolve().parents[1]
data = root / "measurements"


def load(name):
    return json.loads((data / name).read_text(encoding="utf-8-sig"))


def rows(name):
    with (data / name).open(encoding="utf-8", newline="") as file:
        return list(csv.DictReader(file))


def digest(file):
    return hashlib.sha256(file.read_bytes()).hexdigest()


def check(condition, name):
    if not condition:
        raise ValueError(name)


def main():
    sha = digest(root / "deep.exe")
    model = load("hot070/model.json")
    paired = load("paired/summary.json")
    edits = load("edits/summary.json")
    parallel = load("parallel070/summary.json")
    checkout = load("checkout/summary.json")
    preview = load("preview/summary.json")
    owner = load("workspace-owner.json")
    structured = load("structured/summary.json")
    for item in [model, parallel["environment"], checkout, preview, owner, structured, load("loop_diff.json")]:
        check(item["exe_sha256"] == sha, "executable in measurement")
    check(load("proof.json")["binary"] == paired["exe_sha256"]["Deep 0.7.0"] == edits["exe_sha256"][1] == sha,
          "executable in paired runs")
    full = load("fullcomparison/summary.json")
    check(full["exe_sha256"] == edits["exe_sha256"] and full["source_sha256"] == model["source_sha256"], "full run")
    full050 = load("full050/summary.json")
    check(full050["exe_sha256"][1] == sha and full050["source_sha256"] == model["source_sha256"], "full vs 0.5")
    for comparison in ["full050", "fullcomparison"]:
        run = load(comparison + "/summary.json")
        records = [json.loads(s) for s in (data / comparison / "events.jsonl").read_text(encoding="utf8").splitlines()]
        check(len(records) == 2 * (run["pairs"] + 1) and
              all(r["reply"]["values"] == records[0]["reply"]["values"] and
                  r["reply"]["verified"] == 154 for r in records), comparison)
        times = [[r["ms"] for r in records if r["tool"] == i and r["round"] >= 0] for i in range(2)]
        check(run["pairs"] == run["faster"] == 10 and
              all(len(t) == 10 for t in times) and all(new < old for old, new in zip(*times)) and
              [statistics.median(t) for t in times] == run["median_ms"], comparison + " timings")
    for name in ["upgrade", "upgrade041"]:
        upgrade = load(name + ".json")["meta"]
        check(upgrade["sha256"][-1] == sha and upgrade["copies_audited"] and upgrade["original_history_preserved"]
              and upgrade["original"] == upgrade["restored"] and upgrade["before"] == upgrade["after"], name)
    for directory in ["compute070", "repeat070"]:
        env = load(directory + "/environment.json")
        check(env["deep_sha256"] == sha, directory)
        raw = rows(directory + "/raw.csv")
        check(len(raw) == env["checked_results"], "calculation rows")
        for source, expected in env["sources"].items():
            check(digest(root / "experiment/compute" / source) == expected, source)
    check(len(rows("paired/pairs.csv")) == (paired["pairs"] + paired["preheat"]) * 8, "pairs")
    check(edits["source_sha256"] == model["source_sha256"] == owner["large"]["source_sha256"]
          == parallel["environment"]["source_sha256"], "generated sources")
    hot = load("hot070/verification.json")
    check(hot["restorations"] == 96 and hot["initial_state"] == hot["final_state"] and
          hot["independent_audits"] == 8 and hot["failed_edits_unchanged"] == 4, "rollback")
    for label, group in parallel["results"].items():
        check(group["accepted_edits"] == (5 if label == "conflict_merge" else 40), label)
    check(parallel["results"]["conflict_merge"]["conflicts"] == 35, "conflicts")
    check(structured["original_state"] == structured["final_state"] and
          structured["failed_check"] == "checks.test_reserve_limit", "secondary output")
    check(owner["verified"] and owner["scope_revoked"] and owner["large"]["first_state"] ==
          owner["large"]["restored_state"] and load("ordinary-owner.json")["verified"], "owner")
    stream = checkout["stream"]
    check(stream[0]["output_sha256"] == stream[2]["output_sha256"] != stream[1]["output_sha256"]
          and all(row["valid"] == 1000 and row["invalid"] == 12 for row in stream)
          and checkout["compiled"] == [1, 0], "checkout")
    check(all(preview[k] for k in ("publication_matches", "identical_objects", "restored", "negative_preserved")),
          "preview")
    token_rows = [r for r in rows("mega_tokens/tokens.csv") if r["encoding"] == "o200k_base"]
    check([int(r["total"]) for r in token_rows] == [213040, 123164, 3376, 2534] and
          [int(r["releases"]) for r in token_rows] == [8, 8, 8, 1], "token comparison")
    states = rows("mega_tokens/states.csv")
    check(all(item["value"] == item["expected"] for item in states), "token workload")
    final = [item for item in states if item["step"] == "8"]
    check(len(final) == 4 and len({item["state"] for item in final}) == 1, "token states")
    application = load("application/summary.json")
    graph = application["workspace"]
    server = load("server.json")
    formal = load("proof070.json")
    inv = load("inventory.json")
    check(all(m["exe_sha256"] == sha for m in (application, server, formal, inv)), "application binary")
    check(digest(root / "invoice_server.exe") == server["server_sha256"] and
          server["connections"] == 123 and server["stale_rejected"] and server["exited"], "server")
    check(server["warehouse_lock"] == application["source_lock"] == digest(root / "examples/warehouse/deep.lock"),
          "application lock")
    check(graph["recovered"] and graph["prior"] == graph["restored"] != graph["after"]
          and graph["output_sha256"][0] == graph["output_sha256"][4] and graph["packages"] == 155
          and application["refused_row"] == application["cases"]+1, "workspace tasks")
    outputs = graph["output_sha256"]
    check(len(outputs) == 5 and len(set(outputs)) == 3 and outputs == outputs[::-1] and
          graph["sample_per_release"] == 512 and application["cases"] == 8192 and
          application["trials"] == 5 and application["recovered"] and
          application["counterexample"]["args"] == [37], "historical invoices and recovery")
    check(formal["candidate_head_preserved"] and formal["restored"] and inv["valid"] == 1000, "contract and inventory")
    grids = [dict(pair.split("=") for pair in line.split(",")[1:])
             for line in (data / "proof-grid.txt").read_text(encoding="utf-8-sig").splitlines()
             if not line.startswith("proof_grid,")]
    check(len(grids)==5 and sum(int(g["tuples"]) for g in grids) == 58046 and
          sum(int(g["certified"] if "certified" in g else g["proved"]) for g in grids) == 780 and
          sum(int(g["witnesses"]) for g in grids) == 1503 and
          all(g["invalid"] == g["witnesses"] and g.get("false_proofs","0") == "0" for g in grids),
          "proof generation")
    for build in ["release", "debug"]:
        logs = (data / (build + "-tests.txt")).read_text(encoding="utf-8-sig")
        check(sum(map(int, re.findall(r"test result: ok\. (\d+) passed", logs))) == 137
              and "FAILED" not in logs, build)
    print(json.dumps(dict(ok=True, exe_sha256=sha, package_functions=model["functions"],
                          release_and_debug_each=137, checkout_rows=len(stream)*1012,
                          application_rows=application['cases'], proof_programs=2283)))


if __name__ == "__main__":
    main()
