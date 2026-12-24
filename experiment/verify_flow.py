"""Replay the 0.4 contract examples and validate an optional legacy upgrade."""
import argparse
import json
import shutil
import subprocess
import tempfile
from pathlib import Path

root = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser()
parser.add_argument("--out", type=Path, required=True)
parser.add_argument("--legacy", type=Path)
options = parser.parse_args()
if options.out.exists():
    raise FileExistsError(options.out)
exe = root/"deep.exe"
events = []

def case(*args, fail=None, tool=exe):
    p = subprocess.run([tool,*args],cwd=wd,capture_output=True,encoding="utf8",timeout=20)
    if len(p.stdout.splitlines()) != 1:
        raise ValueError(p.stdout)
    result = json.loads(p.stdout)
    if result["ok"] != (fail is None) or result.get("code")!=fail or p.returncode!=int(fail is not None):
        raise ValueError((args,result,p.returncode))
    events.append({"legacy":tool!=exe,"args":args,"reply":result})
    return result

def require(assertion):
    if not assertion:
        raise RuntimeError(events[-1])

with tempfile.TemporaryDirectory(prefix="deep-verify-") as tmp:
    wd = Path(tmp)
    shutil.copytree(root/"examples/verified",wd/"shop")
    shutil.copytree(root/"examples/patch",wd/"edit")
    case("init","shop","v1")
    head = wd/"shop/.deep/HEAD"
    previous = head.read_bytes()
    impact = case("impact","shop","billing.refund")
    require(impact["affected_range_targets"] == ["checks.rounding"])
    probe = case("probe","shop","billing.pages","-2","200")
    require(probe["checked"]==201 and probe["excluded"]==2)
    r = case("patch","shop","v1","v2","billing.pages","edit/missed-page.body",fail="E_ENSURES")
    require(r["counterexample"]==dict(function="billing.pages",args=[37],result=3))
    require(head.read_bytes()==previous)
    r = case("patch","shop","v1","v2","billing.refund","edit/missed-cent.body",fail="E_PROPERTY")
    require(r["counterexample"]==dict(function="checks.rounding",args=[10],result=False))
    require(head.read_bytes()==previous)
    case("patch","shop","v1","v2","billing.pages","edit/front.body")
    for v in ["v1","v2"]:
        report=case("evidence","shop",v)
        require(report["not_observed"]==2 and report["observed"]==4 and report["proof"]=="not_proven")
        require(case("audit","shop",v)["evidence_match"])
    if options.legacy:
        old = options.legacy.resolve()
        shutil.copytree(root/"examples/orders",wd/"legacy")
        case("init","legacy","old",tool=old)
        require(not case("evidence","legacy","old")["recorded"])
        case("audit","legacy","old",fail="E_POLICY")
        case("patch","legacy","old","new","billing.pages","edit/front.body")
        require(case("run","legacy","old")["value"]==dict(first=10,second=14))
        require(case("audit","legacy","new")["evidence_match"])
        case("run","legacy",tool=old,fail="E_INTEGRITY")
with options.out.open("x",encoding="utf8") as f:
    for row in events:
        print(json.dumps(row),file=f)
print(len(events),"verification steps checked")
