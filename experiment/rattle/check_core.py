"""Run the pinned AnTT accept/reject corpus, one file per independent CLI invocation."""
from pathlib import Path
import argparse,subprocess,json,hashlib,time,random,csv,statistics,re

def digest(f):
    return hashlib.sha256(f.read_bytes()).hexdigest()


def run(exe, tree, out):
    wd=tree/'antt/fixtures'
    files=sorted([f.relative_to(wd).as_posix() for mode in ['accept','reject'] for f in (wd/mode).rglob("*.core.antt")])
    if len(files)!=2293:
        raise RuntimeError("incomplete corpus")
    random.Random(770).shuffle(files)
    rows=[]
    out.mkdir(parents=True)
    init=digest(exe)
    for i,f in enumerate(files):
        source=wd/f
        label=source.read_bytes().splitlines()[0].decode().strip()
        truth, rest = (label.split(': ',1)[1]+' ').split(' ',1)
        if truth!=f.split('/')[0]:raise ValueError(label)
        kind=re.match(r'\[(.*?)\]',rest)
        kind=kind.group(1) if kind else ''
        def check(args):
            start=time.perf_counter_ns()
            p=subprocess.run([exe,'--kernel','new','-j','1',*args,f],cwd=wd,capture_output=True,timeout=30)
            return p.returncode,(p.stdout+p.stderr).decode(errors='replace'),(time.perf_counter_ns()-start)/1e6
        rc,result,total=check([])
        axioms=''
        if rc==1 and 'does not name them:' in result and '--allow-axioms' in result:
            axioms=result.split('does not name them:')[1].strip().splitlines()[0].replace(', ',',')
            rc,result,t=check(['--allow-axioms',axioms])
            total+=t
        agree=(rc==int(truth=='reject'))
        hit=bool(kind and (kind+':' in result or '('+kind+')' in result))
        rows.append(dict(file=f,sha256=digest(source),truth=truth,kind=kind,axioms=axioms,exit=rc,
                         agree=int(agree),matched_kind=int(hit),ms=round(total,4)))
        if not agree and i<50:print(f,result[-250:],flush=True)
        if i%200==199:print(i+1,flush=True)
    if digest(exe)!=init:raise ValueError('binary changed')
    with (out/'core.csv').open('w',encoding='utf8',newline='') as handle:
        writer=csv.DictWriter(handle,fieldnames=rows[0].keys())
        writer.writeheader()
        writer.writerows(rows)
    report=dict(exe_sha256=init,seed=770,files=len(rows),axiom_rechecks=sum(bool(r['axioms']) for r in rows))
    for mode in ['accept','reject']:
        group=[r for r in rows if r['truth']==mode]
        times=sorted(r['ms'] for r in group)
        report[mode]=dict(count=len(group),agree=sum(r['agree'] for r in group),kind_hits=sum(r['matched_kind'] for r in group),
                          median_ms=statistics.median(times),p95_ms=times[(len(times)*95-1)//100])
    print(report)
    (out/'core.json').write_text(json.dumps(report,indent=2)+'\n',encoding='utf8')


if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('exe',type=Path)
    p.add_argument('tree',type=Path)
    p.add_argument('out',type=Path)
    a=p.parse_args()
    run(a.exe.resolve(),a.tree.resolve(),a.out.resolve())
