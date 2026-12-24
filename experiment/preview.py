"""Issue 21 accepted and one rejected preview. Only an explicit publish may change history."""
from pathlib import Path
import hashlib, json, argparse, statistics, subprocess, time, shutil
import mega_gen as m
import tiktoken
EXE=Path(__file__).resolve().parents[1]/'deep.exe'

def check(test,data):
    if not test:raise ValueError(str(data)[:500])

def run(repo,root):
    root.mkdir(parents=True)
    db=root/'repo/.deep-work'
    shutil.copytree(repo/'.deep-work',db)
    count=lambda:len(list((db/'objects').iterdir()))
    n=count()
    initial=(db/'HEAD').read_bytes()
    history=[]
    def ask(q,err=None):
        start=time.perf_counter_ns()
        client.stdin.write((q+'\n').encode())
        client.stdin.flush()
        line=client.stdout.readline()
        ms=(time.perf_counter_ns()-start)/1e6
        r=json.loads(line)
        history.append(dict(request=q,reply=r,ms=ms))
        check(r['ok']==(not err) and r.get('code')==err,(q,r))
        return r,ms
    with subprocess.Popen([str(EXE),'ws','serve','repo'],cwd=root,stdin=subprocess.PIPE,stdout=subprocess.PIPE) as client:
        try:
            v0=ask('status')[0]
            check(v0['version']=='v0' and v0['packages']==154,v0)
            elapsed=[]
            for i in range(21):
                name=m.target(i)
                change=100+i
                (root/'edit.body').write_bytes(m.body(name,change).encode())
                row,ms=ask('try-patch v0 '+name+' edit.body')
                check(row['published']==False and row['values']==m.values({name:change}) and row['verified']==4,row)
                if i:elapsed.append(ms)
                if i==10:
                    (root/'fail.body').write_text(m.body(name,-1),encoding='ascii')
                    ask('try-patch v0 '+name+' fail.body','E_ENSURES')
            check(initial==(db/'HEAD').read_bytes() and count()==n and len(ask('log')[0]['history'])==1,'uncommitted write')
            ok=ask('patch v0 v1 '+name+' edit.body')[0]
            check(ok['state']==row['candidate_state'] and ok['values']==row['values'],ok)
            ask('try-patch v0 '+name+' edit.body','E_STALE')
            restored=ask('rollback v1 v2 v0 '+name)[0]
            check(restored['state']==v0['state'],'restore')
            check(ask('audit')[0]['evidence_match'],'audit')
            ask('quit')
        finally:
            client.stdin.close()
    (root/'events.jsonl').write_text(''.join(json.dumps(r,separators=(',',':'))+'\n' for r in history),encoding='utf8')
    # Exact read-only messages with LF, no file contents or candidate outputs added.
    encoding=tiktoken.get_encoding('o200k_base')
    tokens={}
    with (root/'context.jsonl').open('w',encoding='utf8',newline='\n') as f:
        for mode,target in [('show','shop000.book00'),('body',m.target()),('context',m.target())]:
            cmd=f'deep.exe --compact ws {mode} repo {target} v0\n'
            reply=subprocess.check_output([str(EXE),*cmd.split()[1:]],cwd=root).decode()
            r=json.loads(reply)
            check(r['ok'] and r['version']=='v0',r)
            if mode=='body':body=r['body']
            if mode=='context':check(r['body']==body and r['declaration'] and 'affected_tests' in r,r)
            tokens[mode]=len(encoding.encode_ordinary(cmd))+len(encoding.encode_ordinary(reply))
            f.write(json.dumps(dict(command=cmd,reply=reply),separators=(',',':'))+'\n')
    summary=dict(exe_sha256=hashlib.sha256(EXE.read_bytes()).hexdigest(),median_ms=statistics.median(elapsed),
        p95_ms=sorted(elapsed)[18],n=20,identical_objects=True,publication_matches=True,
        restored=True,negative_preserved=True,encoding='o200k_base',read_tokens=tokens)
    (root/'summary.json').write_text(json.dumps(summary,indent=2)+'\n',encoding='utf8')
    print(summary)
if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("repo",type=Path)
    p.add_argument("out",type=Path)
    args=p.parse_args()
    run(args.repo.resolve(),args.out.resolve())
