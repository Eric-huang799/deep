"""AB/BA within each hot pair. Same two Deep programs, no system configuration changes."""
from pathlib import Path
from contextlib import ExitStack
import csv, hashlib, json, statistics, subprocess, tempfile, time, argparse
ROOT=Path(__file__).resolve().parents[1]
def digest(f):return hashlib.sha256(f.read_bytes()).hexdigest()
def main(old,out):
    out.mkdir(parents=True,exist_ok=False)
    current=ROOT/'deep.exe'
    source=ROOT/'experiment/compute/calc.deep'
    binaries=[old.resolve(),current]
    labels=[subprocess.check_output([e,'--version']).decode().strip() for e in binaries]
    assert labels==['Deep 0.6.0','Deep 0.7.0']
    meta=dict(exe_sha256={k:digest(e) for k,e in zip(labels,binaries)},source_sha256=digest(source),pairs=121,preheat=20,results={})
    rows=[]
    for shape in ('direct','split'):
        for backend in ('native','verify'):
            with tempfile.TemporaryDirectory(dir=out) as td, ExitStack() as stack:
                clients=[]
                for i,e in enumerate(binaries):
                    repo=Path(td)/str(i)
                    repo.mkdir()
                    (repo/'calc.deep').write_bytes(source.read_bytes())
                    (repo/'app.deep').write_text(f'module app; fn main() -> I64 {{return calc.{shape}(2345,16000);}}\n',encoding='ascii')
                    (repo/'checks.deep').write_text('module checks; fn test_ok() -> Bool {return true;}\n',encoding='ascii')
                    r=json.loads(subprocess.check_output([e,'init',repo,'v0']))
                    assert r['value']==744291008
                    clients.append(stack.enter_context(subprocess.Popen([e,'--backend',backend,'serve',repo],stdin=subprocess.PIPE,stdout=subprocess.PIPE)))
                values=[[],[]]
                for j in range(-20,121):
                    fuel=[]
                    for index in ((0,1) if j%2==0 else (1,0)):
                        c=clients[index]
                        t=time.perf_counter_ns()
                        c.stdin.write(b'run\n')
                        c.stdin.flush()
                        reply=c.stdout.readline()
                        wall=time.perf_counter_ns()-t
                        r=json.loads(reply)
                        assert r["ok"] and r['value']==744291008 and r['backend']==backend
                        ns=r['native_ns']+r['vm_ns']
                        fuel.append(r['fuel_used'])
                        if j>=0:values[index].append(ns)
                        rows.append(dict(shape=shape,backend=backend,pair=j,version=labels[index],wall_ns=wall,ns=ns,native_ns=r['native_ns'],vm_ns=r['vm_ns'],value=r['value'],fuel=r['fuel_used']))
                    assert fuel[0]==fuel[1]
                for c in clients:
                    c.stdin.write(b'quit\n')
                    c.stdin.flush()
                    assert json.loads(c.stdout.readline())['session']=='closed'
                    assert c.wait(timeout=15)==0
                before,after=[statistics.median(a)/1e6 for a in values]
                ratios=[x/y for x,y in zip(*values)]
                meta['results'][f'{shape}_{backend}']=dict(old_ms=before,new_ms=after,speedup=before/after,paired_median=statistics.median(ratios),faster=sum(r>1 for r in ratios))
    (out/'summary.json').write_text(json.dumps(meta,indent=2),encoding='utf8')
    with (out/'pairs.csv').open('w',encoding='utf8',newline='') as f:
        w=csv.DictWriter(f,fieldnames=rows[0])
        w.writeheader()
        w.writerows(rows)
    print(json.dumps(meta))
if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("old",type=Path)
    p.add_argument("out",type=Path)
    a=p.parse_args()
    main(a.old,a.out)
