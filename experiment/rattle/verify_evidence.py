"""Offline consistency checks for this experiment, without executing the checker."""
import csv
import hashlib
import json
import statistics
from pathlib import Path

root = Path(__file__).resolve().parent
data = root/"measurements"


def read_json(f):
    return json.loads(f.read_text(encoding="utf-8-sig"))


def read_csv(f):
    with f.open(encoding="utf-8", newline="") as handle:
        return list(csv.DictReader(handle))


def check(ok, detail):
    if not ok:
        raise ValueError(detail)


def digest(name):
    return hashlib.sha256((root/name).read_bytes()).hexdigest()


def timing(folder):
    summary=read_json(folder/"summary.json")
    events=read_csv(folder/"events.csv")
    check(digest("calc.rt")==summary["source_sha256"],"Rattle input digest")
    for key in sorted({e["group"] for e in events}):
        points=[e for e in events if e["group"]==key and int(e["iteration"])>=0]
        group=summary[key]
        if group.get("complete",True) is False:
            continue
        times=[float(e["wall_ms"]) for e in points]
        check(group["n"]==len(points),key)
        check(group["median_ms"]==statistics.median(times),key)
        check(group["min_ms"]==min(times) and group["max_ms"]==max(times),key)
        check(all(int(e['code'])==int(key=='wrong_proof') for e in points),key)
        if "answer" in group:
            check(all(e["answer"]==group["answer"] for e in points),key)
    return summary


if __name__=="__main__":
    main=timing(data)
    rows=read_csv(data/"core.csv")
    labels=read_json(data/"core.json")
    cross=read_json(data/"recheck.json")
    check(len(rows)==len({r["file"] for r in rows})==labels["files"]==cross["total"]==2293,"corpus")
    check(sum(bool(r["axioms"]) for r in rows)==labels["axiom_rechecks"]==102,"axioms")
    check(cross["binary"]==main["exe_sha256"] and not cross["mismatches"],"CLI cross-check")
    check(set(r["file"] for r in rows if r["agree"]=="0")==set(r[0] for r in cross["rechecks"]),"rechecks")
    for k in ["accept","reject"]:
        group=[r for r in rows if r["truth"]==k]
        check(len(group)==labels[k]["count"] and sum(int(r["agree"]) for r in group)==labels[k]["agree"],k)
    check("n + 1" in (root/"bench.py").read_text(encoding="utf8"),"negative case")
    if (data/"reference/summary.json").is_file():
        ref=timing(data/"reference")
        check(ref["template_sha256"]==digest("driver.antt.in"),"driver")
    print(json.dumps(dict(ok=True, fixtures=len(rows), exe_sha256=main["exe_sha256"])))
