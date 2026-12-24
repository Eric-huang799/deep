"""Same-machine comparison. Python 3.10+, rustc, Node, Deep 0.5.0 on Windows x64.
python measure.py --deep ../../Deep-0.5.0/deep.exe --out new
"""
import argparse, csv, hashlib, json, os, platform, random, statistics, subprocess, sys, tempfile, time
from pathlib import Path
from contextlib import ExitStack
here=Path(__file__).resolve().parent
ap=argparse.ArgumentParser(description=__doc__)
ap.add_argument("--deep",type=Path,required=True)
ap.add_argument("--out",type=Path,required=True)
args=ap.parse_args()
deep=args.deep.resolve()
out=args.out.resolve()
out.mkdir(parents=True,exist_ok=False)
RUSTC=os.environ.get("RUSTC","rustc")
COUNT=16000
SEED=2345
N_HOT=61
N_CLI=17
N_WARM=20
modes=['rust','node','python','native','verify']
shapes=['direct','split']
rng=random.Random(508)
rows=[]
def expected(seed):
    total=0
    for _ in range(COUNT):
        seed=(73*seed+41)%100003
        total+=seed-seed//(12 if seed>=60000 else 30)-(seed*17+5000)//10000
    return total
def run(cmd):
    return subprocess.run(cmd,check=True,capture_output=True,timeout=30).stdout.decode().strip()
def digest(file):
    return hashlib.sha256(file.read_bytes()).hexdigest()
meta={'count':COUNT,'hot_seed':SEED,'hot_rounds':N_HOT,'cli_rounds':N_CLI,'warmups':N_WARM,
      'python':platform.python_version(),'rustc':run([RUSTC,'--version']),'node':run(['node','--version']),
      'deep':run([deep,'--version']),'deep_sha256':digest(deep),
      'os':platform.platform(),'cpu':platform.processor(),'logical_cpu':os.cpu_count(),
      'sources':{f.name:digest(f) for f in (here/'calc.deep',here/'calc.rs',here/'calc.js',here/'calc.py',here/'measure.py')}}
def record(phase,shape,impl,i,seed,result,wall,value):
    r=json.loads(result)
    if r.get('ok',True)!=True or r['value']!=value:
        raise ValueError((impl,shape,i,r,value))
    if impl in ('verify','native'):
        assert r['backend']==impl and (impl!='native' or r['vm_ns']==0)
        ns=r['native_ns']+r['vm_ns']
    else:
        ns=r['ns']
    assert ns>0
    rows.append(dict(phase=phase,shape=shape,impl=impl,trial=i,seed=seed,value=r['value'],
        compute_ns=ns,wall_ns=wall,vm_ns=r.get('vm_ns'),native_ns=r.get('native_ns'),
        build_us=r.get('build_us'),fuel=r.get('fuel_used')))
def command(impl,shape,seed=None):
    if impl in ('native','verify'):
        cmd=[deep,'--backend',impl]
        if seed is None:
            return cmd+['serve',root/shape]
        return cmd+['call',here/'calc.deep',shape,str(seed),str(COUNT)]
    cmd={'rust':[root/'compiled.exe'],'node':['node',here/'calc.js'],'python':[sys.executable,here/'calc.py']}[impl]
    cmd.extend([shape,str(COUNT)])
    if seed is not None: cmd.append(str(seed))
    return cmd
with tempfile.TemporaryDirectory(dir=out) as tmp:
    root=Path(tmp)
    build=['--edition=2021','-C','opt-level=3','-C','overflow-checks=yes']
    meta['rust_flags']=build
    run([RUSTC,*build,here/'calc.rs','-o',root/'compiled.exe'])
    truth=expected(SEED)
    for shape in shapes:
        repo=root/shape
        repo.mkdir()
        (repo/'calc.deep').write_bytes((here/'calc.deep').read_bytes())
        (repo/'app.deep').write_text(f'module app; fn main() -> I64 {{return calc.{shape}({SEED},{COUNT});}}\n',encoding='ascii')
        (repo/'checks.deep').write_text('module checks; fn test_ok() -> Bool {return true;}\n',encoding='ascii')
        assert json.loads(run([deep,'init',repo,'v0']))['value']==truth
        with ExitStack() as stack:
            pool={impl:stack.enter_context(subprocess.Popen(command(impl,shape),stdin=subprocess.PIPE,stdout=subprocess.PIPE)) for impl in modes}
            for i in range(-N_WARM,N_HOT):
                for impl in rng.sample(modes,len(modes)):
                    proc=pool[impl]
                    msg=b'run\n' if impl in ('native','verify') else f'{SEED}\n'.encode()
                    start=time.perf_counter_ns()
                    proc.stdin.write(msg)
                    proc.stdin.flush()
                    reply=proc.stdout.readline()
                    elapsed=time.perf_counter_ns()-start
                    record('warmup' if i<0 else 'hot',shape,impl,i,SEED,reply,elapsed,truth)
            for impl,proc in pool.items():
                if impl in ('native','verify'):
                    proc.stdin.write(b'quit\n')
                    proc.stdin.flush()
                    assert json.loads(proc.stdout.readline())['session']=='closed'
                proc.stdin.close()
                assert proc.wait(timeout=15)==0
    for i in range(N_CLI):
        seed=(SEED+1877*i)%100003
        value=expected(seed)
        pairs=[(impl,shape) for impl in modes for shape in shapes]
        for impl,shape in rng.sample(pairs,len(pairs)):
            cmd=command(impl,shape,seed)
            start=time.perf_counter_ns()
            reply=run(cmd)
            elapsed=time.perf_counter_ns()-start
            record('cli',shape,impl,i,seed,reply,elapsed,value)
summary=[]
for phase in ['hot','cli']:
    for shape in shapes:
        for impl in modes:
            subset=[r for r in rows if (r['phase'],r['shape'],r['impl'])==(phase,shape,impl)]
            row=dict(phase=phase,shape=shape,impl=impl,n=len(subset))
            for col in ['compute_ns','wall_ns','vm_ns','native_ns']:
                data=[r[col] for r in subset if r[col] is not None]
                if not data: continue
                for label,f in [('median',statistics.median),('p95',lambda x:sorted(x)[(len(x)*95+99)//100-1])]:
                    row[col[:-3]+'_'+label+'_ms']=round(f(data)/1e6,6)
            summary.append(row)
            print(phase,shape,impl,row['compute_median_ms'],row['wall_median_ms'])
for filename,records in [('raw.csv',rows),('summary.csv',summary)]:
    with (out/filename).open('w',newline='',encoding='utf-8') as file:
        w=csv.DictWriter(file,fieldnames=list(dict.fromkeys(k for r in records for k in r)))
        w.writeheader()
        w.writerows(records)
meta['checked_results']=len(rows)
(out/'environment.json').write_text(json.dumps(meta,indent=2)+'\n',encoding='utf-8')
