"""Force the Rattle reference front end's compile_crate verdict. Does not generate executable bytes."""
import argparse,csv,hashlib,json,os,subprocess,statistics,time
from pathlib import Path

here=Path(__file__).resolve().parent


def sha(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()


def run(exe,tree,out):
    out.mkdir(parents=True)
    scratch=tree/out.name
    driver=scratch/'driver'
    (driver/'src').mkdir(parents=True)
    cfg={'name':'Run','mounts':{'RattleReference':'../../rattle/reference'},
         'native-extensions':['nat','char','string']}
    (driver/'antt-project.json').write_bytes(json.dumps(cfg).encode())
    source=driver/'src/Lib.antt'
    env=dict(os.environ,ANTT_CACHE_DIR=str(scratch/'cache'),TERM='dumb')
    args=['nf','--whole','-j','1','--step-limit','600000000',source.relative_to(tree),'value']
    template=(here/'driver.antt.in').read_text(encoding='utf8')
    task=' '.join((here/'calc.rt').read_text(encoding='utf8').split())
    net,direct,split=['fn '+part.strip() for part in task.split('fn ')[1:]]
    groups=[('entry','fn main() -> u8 { 42 }'),('net',net),('direct',direct),
            ('split',net+' '+split),('all',task),
            ('wrong_type','fn main() -> u8 { true }'), ('wrong_syntax',net.replace('p / 30','p / ',1))]
    rows=[]
    meta=dict(exe_sha256=sha(exe),template_sha256=sha(here/'driver.antt.in'),source_sha256=sha(here/'calc.rt'),
              version=subprocess.check_output([exe,'--version']).decode().strip())
    for group,code in groups:
        assert code.isascii() and not any(c in code for c in ['"','\\','//','/*'])
        source.write_bytes(template.replace('@SOURCE@',code).encode())
        for i in range(-1,5):
            start=time.perf_counter_ns()
            p=subprocess.run([exe,*args],capture_output=True,cwd=tree,env=env,timeout=90)
            ms=(time.perf_counter_ns()-start)/1e6
            answer=p.stdout.decode(errors='replace').strip()
            log=(p.stdout+p.stderr).decode(errors='replace').replace('\\','/').replace(tree.as_posix(),'<root>')
            print(group,i,round(ms,2),p.returncode,answer[:150],flush=True)
            if i<1:(out/(group+('-warmup.log' if i<0 else '.log'))).write_text(log,encoding='utf8')
            row=dict(group=group,iteration=i,wall_ms=round(ms,4),code=p.returncode,answer=answer,source_sha256=sha(source))
            rows.append(row)
            if p.returncode!=0:
                if i==-1:
                    cfgargs=['check','-j','1','--step-limit','600000000',source.relative_to(tree)]
                    d=subprocess.run([exe,*cfgargs],capture_output=True,cwd=tree,env=env,timeout=90)
                    details=(d.stdout+d.stderr).decode(errors='replace').replace('\\','/').replace(tree.as_posix(),'<root>')
                    (out/(group+'-check.log')).write_text(details,encoding='utf8')
                break
        sample=[r for r in rows if r['group']==group and r['iteration']>=0 and r['code']==0]
        times=[r['wall_ms'] for r in sample]
        if len(times)==5 and len(set(r['answer'] for r in sample))==1:
            meta[group]=dict(n=5,median_ms=statistics.median(times),min_ms=min(times),max_ms=max(times),answer=sample[0]['answer'])
        else:
            meta[group]=dict(n=len(times),complete=False)
        with (out/'events.csv').open('w',encoding='utf8',newline='') as f:
            w=csv.DictWriter(f,fieldnames=rows[0].keys())
            w.writeheader()
            w.writerows(rows)
        (out/'summary.json').write_text(json.dumps(meta,indent=2)+'\n',encoding='utf8')
        if group=='entry' and not sample:raise RuntimeError('check the entry diagnostics')
    if sha(exe)!=meta['exe_sha256']:raise ValueError('binary changed')


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('exe',type=Path)
    parser.add_argument('tree',type=Path)
    parser.add_argument('out',type=Path)
    a=parser.parse_args()
    run(a.exe.resolve(),a.tree.resolve(),a.out.resolve())
