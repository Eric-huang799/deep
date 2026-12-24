"""Run Rattle's published integer proofs and reference grammar via the official AnTT sources."""
import argparse,csv,hashlib,json,os,subprocess,statistics,time,shutil
from pathlib import Path
HERE=Path(__file__).resolve().parent


def digest(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()


def run(exe,tree,out):
    out.mkdir(parents=True)
    scratch=tree/out.name
    scratch.mkdir()
    cache=scratch/'cache'
    env=dict(os.environ,ANTT_CACHE_DIR=str(cache),TERM='dumb')
    rows=[]
    def measure(group,i,args,rc=0):
        start=time.perf_counter_ns()
        proc=subprocess.run([exe,*args],capture_output=True,timeout=120,cwd=tree,env=env)
        elapsed=(time.perf_counter_ns()-start)/1e6
        out_txt=proc.stdout.decode(errors='replace').replace('\\','/')
        err=proc.stderr.decode(errors='replace').replace('\\','/')
        text=out_txt+err
        if proc.returncode!=rc:raise RuntimeError((group,proc.returncode,text[:500],text[-400:]))
        clean=text.replace(tree.as_posix(),'<root>')
        if i<=0:
            (out/(group.replace(' ','_')+('.log' if i==0 else '-warmup.log'))).write_text(clean,encoding='utf8')
        rows.append(dict(group=group,iteration=i,wall_ms=round(elapsed,4),code=rc,
                         stdout=out_txt.strip()[:32] if args[0]=='nf' else '',diagnostic=clean.strip().splitlines()[-1]))
        print(group,i,round(elapsed,1),flush=True)
        return text
    meta=dict(exe_sha256=digest(exe),source_sha256=digest(HERE/'calc.rt'),threads=2,
              version=subprocess.check_output([exe,'--version']).decode().strip())
    target=tree/'rattle/logic/semantics/integers'
    local=scratch/'proof'
    shutil.copytree(target,local)
    proj=local/'antt-project.json'
    cfg=json.loads(proj.read_text(encoding='utf8'))
    cfg['mounts']={k:os.path.relpath(target/v,local).replace('\\','/') for k,v in cfg['mounts'].items()}
    proj.write_bytes(json.dumps(cfg).encode())
    inputs=sorted((target/'src').rglob('*.antt'))
    meta['proof_inputs']={f.relative_to(target).as_posix():digest(f) for f in inputs}
    args=['check','-j','2',local.relative_to(tree)]
    for i in range(3):
        reply=measure('uncached',i,[*args,'--no-cache'])
        if '3651 declaration(s) admitted, 0 not' not in reply:raise ValueError(reply[-400:])
    for i in range(-1,7):
        reply=measure('repeat',i,args)
        if "0 not" not in reply:raise ValueError(reply[-400:])
    f=local/'src/Proofs/Integer.antt'
    original=f.read_text(encoding='utf8')
    for i in range(7):
        amount=i+1
        f.write_bytes((original+f"\npub test{amount} : (n : ℕ) → n + {amount} ≡ {amount} + n\ntest{amount} n = omega\n").encode())
        reply=measure('one_proof',i,args)
        if '51 declaration(s) admitted, 0 not' not in reply:raise ValueError(reply[-400:])
    f.write_bytes((original+"\npub impossible : (n : ℕ) → n + 1 ≡ n\nimpossible n = omega\n").encode())
    reply=measure('wrong_proof',0,args,1)
    if 'impossible' not in reply:raise ValueError(reply[-400:])
    f.write_bytes(original.encode())
    reply=measure('restore',0,args)
    if '0 not' not in reply:raise ValueError(reply[-400:])
    driver=scratch/'driver'
    (driver/'src').mkdir(parents=True)
    cfg={'name':'Run','mounts':{'RattleReference':'../../rattle/reference','Rattle.syntax.specs':'../../rattle/reference/mounts/syntax'},
         'native-extensions':['nat','char','string']}
    (driver/'antt-project.json').write_bytes(json.dumps(cfg).encode())
    file=driver/'src/Lib.antt'
    def syntax(code):
        # Inputs in this benchmark are ASCII and contain only arithmetic, braces and control flow.
        assert code.isascii() and not any(x in code for x in ['"','\\','//','/*'])
        depth=0
        bodies=[]
        for i,c in enumerate(code):
            if c=='{':
                if depth==0:start=i
                depth+=1
            elif c=='}':
                depth-=1
                if depth==0:bodies.append(code[start:i+1])
        assert depth==0
        conditions=' '.join('&& is_some (body (from_source (text "'+body+'")))' for body in bodies)
        return (HERE/'syntax.antt.in').read_text(encoding='utf8').replace('@SOURCE@',code).replace('@CHECKS@',conditions)
    args=['nf','--whole','-j','2','--step-limit','200000000',file.relative_to(tree),'value']
    task=' '.join((HERE/'calc.rt').read_text(encoding='utf8').split())
    net,direct,split=['fn '+part.strip() for part in task.split('fn ')[1:]]
    for group,code,want in [('entry','fn main() -> u8 { 42 }','valid'),('net',net,'valid'),
                           ('direct',direct,'valid'),('split',split,'valid'),
                           ('bad_body',net.replace('p / 30','p / ',1),'invalid')]:
        file.write_bytes(syntax(code).encode())
        for i in range(-1,5):
            text=measure(group,i,args)
            if '"'+want+'"' not in text:raise ValueError(text[:360])
    if digest(exe)!=meta['exe_sha256']:raise ValueError("binary changed")
    with (out/'events.csv').open('w',encoding='utf8',newline='') as f:
        w=csv.DictWriter(f,fieldnames=rows[0].keys())
        w.writeheader()
        w.writerows(rows)
    for g in sorted(set(item['group'] for item in rows)):
        points=[it['wall_ms'] for it in rows if it['iteration']>=0 and it['group']==g]
        meta[g]=dict(n=len(points),median_ms=statistics.median(points),min_ms=min(points),max_ms=max(points))
    (out/'summary.json').write_text(json.dumps(meta,indent=2)+'\n',encoding='utf8')


if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('exe',type=Path)
    p.add_argument('tree',type=Path)
    p.add_argument('out',type=Path)
    a=p.parse_args()
    run(a.exe.resolve(),a.tree.resolve(),a.out.resolve())
