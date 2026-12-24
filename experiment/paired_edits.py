"""Interleave 0.6.0/0.7.0 local edits on two new full-size projects."""
from contextlib import ExitStack
from pathlib import Path
import argparse, json, subprocess, statistics, hashlib, time, tempfile
import mega_gen as model

EXE=Path(__file__).resolve().parents[1]/'deep.exe'
def check(c,msg):
    if not c:raise RuntimeError(str(msg)[:500])
def run(old,out):
    out.mkdir(parents=True)
    tools=[old,EXE]
    events=[]
    meta=dict(exe_sha256=[hashlib.sha256(e.read_bytes()).hexdigest() for e in tools],edit=[],undo=[])
    with tempfile.TemporaryDirectory(dir=out) as temp, ExitStack() as cleanup:
        root=Path(temp)
        clients=[]
        v0=[]
        for i,binary in enumerate(tools):
            repo=root/str(i)
            info=model.generate(repo)
            if i==0:meta.update(source_sha256=info['source_sha256'],functions=info['functions'],lines=info['code_lines'])
            check(meta['source_sha256']==info['source_sha256'],'source mismatch')
            r=json.loads(subprocess.check_output([binary,'ws','init',repo,'v0']))
            check(r['values']==model.values(),'incorrect initial')
            v0.append(r['state'])
            clients.append(cleanup.enter_context(subprocess.Popen([binary,'ws','serve',repo],cwd=root,stdin=subprocess.PIPE,stdout=subprocess.PIPE)))
        def req(i,cmd,j):
            c=clients[i]
            data=(cmd+'\n').encode()
            t=time.perf_counter_ns()
            c.stdin.write(data)
            c.stdin.flush()
            line=c.stdout.readline()
            elapsed=(time.perf_counter_ns()-t)/1e6
            r=json.loads(line)
            check(r['ok'],r)
            events.append(dict(tool=i,round=j,request=cmd,ms=elapsed,reply=r))
            return r,elapsed
        baseline=model.values()
        head='v0'
        for j in range(21):
            name=model.target(j)
            delta=201+j
            expected=model.values({name:delta})
            (root/'edit.body').write_bytes(model.body(name,delta).encode())
            for i in [1,0] if j%2==0 else [0,1]:
                r,ms=req(i,f'patch {head} p{j} {name} edit.body',j)
                check(r['values']==expected and r['verified']==4, 'edit results')
                undo,back=req(i,f'rollback p{j} r{j} v0 {name}',j)
                check(undo['values']==baseline and undo['state']==v0[i] and undo['verified']==4,'restore results')
            head=f'r{j}'
        for i in range(2):
            check(req(i,'audit',-1)[0]['evidence_match'],'audit')
            req(i,'quit',-1)
            clients[i].stdin.close()
            check(clients[i].wait(timeout=10)==0,'session exit')
    for phase,verb in [('edit','patch'),('undo','rollback')]:
        for i in range(2):
            rows=[e for e in events if e['tool']==i and e['request'].startswith(verb) and e['round']>0]
            times=[e['ms'] for e in rows]
            check(len(times)==20,'missing samples')
            meta[phase].append(dict(median_ms=statistics.median(times),p95_ms=sorted(times)[18],
                              compiled=statistics.median(e['reply']['compiled'] for e in rows)))
    (out/'events.jsonl').write_text(''.join(json.dumps(e,separators=(',',':'))+'\n' for e in events),encoding='utf8')
    (out/'summary.json').write_text(json.dumps(meta,indent=2)+'\n',encoding='utf8')
    print(json.dumps(meta))
if __name__=='__main__':
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument('old',type=Path)
    ap.add_argument('out',type=Path)
    a=ap.parse_args()
    run(a.old.resolve(),a.out.resolve())
