"""Verify upgrade using actual 0.4.1, 0.5.0 or 0.6.0 history. Never change the caller's project."""
import argparse, subprocess, shutil, json, hashlib
from pathlib import Path
import mega_gen as m

def check(ok, context):
    if not ok:
        raise AssertionError(context)

def execute(old, path, large):
    root=path.resolve()
    root.mkdir(parents=True,exist_ok=False)
    old=old.resolve()
    exe=Path(__file__).resolve().parents[1]/"deep.exe"
    events=[]
    def run(tool, op, *args, code=None):
        cmd=["ws",op,"repo",*args]
        proc=subprocess.run([str(tool),*cmd],capture_output=True,cwd=root,timeout=180)
        r=json.loads(proc.stdout)
        check(proc.returncode==(1 if code else 0) and r.get("code")==code,(cmd,proc.returncode,r))
        events.append(dict(compiler="old" if tool==old else "new",request=cmd,reply=r))
        return r
    old_version=subprocess.check_output([str(old),"--version"]).decode().strip().split()[-1]
    check(old_version in ("0.4.1","0.5.0","0.6.0"),"use the actual 0.4.1, 0.5.0 or 0.6.0 executable")
    check(subprocess.check_output([str(exe),"--version"]).strip()==b"Deep 0.7.0","check the current executable")
    size=(128,800) if large else (4,40)
    model=m.generate(root/"repo",*size)
    first=run(old,"init","r1")
    (root/"change.body").write_bytes(m.body(m.target(),71).encode())
    before=run(old,"patch","r1","r2",m.target(),"change.body")
    run(old,"checkpoint")
    archived=run(old,"log")["history"]
    shutil.copytree(root/"repo",root/"backup")
    run(exe,"patch","r2","forbidden",m.target(),"change.body",code="E_POLICY")
    run(exe,"upgrade","r1","invalid",code="E_STALE")
    check(run(exe,"log")["history"]==archived,"legacy history changed before upgrade")
    after=run(exe,"upgrade","r2","v1")
    check(before["values"]==after["values"]==m.values({m.target():71},*size),"unexpected numerical change")
    check(after["verified"]==model["packages"] and not after["cache_hits"],"not a fresh verification")
    run(exe,"upgrade","v1","twice",code="E_POLICY")
    run(exe,"merge","r2","stale",m.target(),"change.body",code="E_CONFLICT")
    run(exe,"audit","r1",code="E_POLICY")
    check(run(exe,"evidence","shop000","r2")["compiler"]==old_version,"legacy evidence")
    check(run(exe,"evidence","shop000","v1")["compiler"]=="0.7.0","new evidence")
    check(run(exe,"audit","v1")["evidence_match"],"upgrade verification")
    restored=run(exe,"rollback","v1","v2","r1",m.target())
    check(restored["values"]==first["values"],"cross-version rollback")
    run(exe,"checkpoint")
    check(run(exe,"log")["history"][2:]==archived,"changed history after upgrade")
    check(run(exe,"audit")["evidence_match"],"current integrity")
    check(json.loads(subprocess.check_output([str(old),"ws","audit","backup","r2"],cwd=root))["evidence_match"],"old backup")
    meta=dict(functions=model["functions"],packages=model["packages"],original=first["value"],before=before["value"],after=after["value"],restored=restored["value"],
              original_history_preserved=True, copies_audited=True,
              sha256=[hashlib.sha256(f.read_bytes()).hexdigest() for f in (old,exe)])
    (root/"upgrade.json").write_text(json.dumps(dict(meta=meta,events=events),indent=2),encoding="utf-8")
    print(json.dumps(meta))

if __name__=="__main__":
    ap=argparse.ArgumentParser()
    ap.add_argument("old",type=Path)
    ap.add_argument("scratch",type=Path)
    ap.add_argument("--large",action="store_true")
    args=ap.parse_args()
    execute(args.old,args.scratch,args.large)
