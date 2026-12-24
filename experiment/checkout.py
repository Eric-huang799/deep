"""Test the checkout pipeline, frozen proofs and incremental cache with a Python oracle."""
import argparse, hashlib, json, random, shutil, subprocess, time
from pathlib import Path

ROOT=Path(__file__).resolve().parents[1]
EXE=ROOT/'deep.exe'
SOURCE=ROOT/'examples/checkout'
def require(c,data):
    if not c: raise ValueError(str(data)[:600])

def bench(root):
    root.mkdir(parents=True)
    repo=root/'orders'
    shutil.copytree(SOURCE,repo)
    replies=[]
    cli=[str(EXE),'--compact']
    def command(*args):
        p=subprocess.run([*cli,*args],cwd=root,timeout=60,capture_output=True,check=True)
        r=json.loads(p.stdout)
        require(r['ok'],r)
        return r
    first=command('init','orders','v0')
    require(first['value']['payable']==2520,first)
    proc=subprocess.Popen([str(EXE),'serve','orders'],cwd=root,stdin=subprocess.PIPE,stdout=subprocess.PIPE)
    def send(cmd,code=None):
        t=time.perf_counter_ns()
        proc.stdin.write((cmd+'\n').encode())
        proc.stdin.flush()
        r=json.loads(proc.stdout.readline())
        replies.append(dict(cmd=cmd,reply=r,ns=time.perf_counter_ns()-t))
        require(r.get("code")==code and r['ok']==(code is None),r)
        return r
    try:
        send('run')
        ctx=send("context pricing.discount")
        require(ctx['proof_required'] and ctx['static_proof']['status']=='proved',ctx)
        send("patch v0 blocked pricing.discount orders/bad.body","E_UNPROVEN")
        require(send('run')['version']=='v0','invalid patch advanced HEAD')
        good=send("patch v0 v1 pricing.discount orders/quarter.body")
        require(good['compiled']==['pricing.discount'] and good['value']['payable']==2100,good)
        back=send("rollback v1 v2 v0 pricing.discount")
        require(back['compiled']==[] and back['value']==first['value'],back)
        audit=send('audit v1')
        require(audit['evidence_match'],audit)
        require(len(send('log')['history'])==3,'incorrect history length')
        send('quit')
    finally:
        proc.stdin.close()
        proc.wait(timeout=10)
    (root/"edit.json").write_text(json.dumps(replies,ensure_ascii=False,indent=2),encoding='utf8')
    rng=random.Random(6229)
    cases=[]
    for i in range(1000):
        buyer=rng.choice(["林","杨","X","A B","🐼","// { }","\"a\"\\"]) + str(i)
        vip=(i%2==0)
        n=rng.randint(1,12)
        if i==0:n=64
        items=[(rng.randint(0,1000000),rng.randint(1,1000)) for _ in range(n)]
        if i==1:items=[(1000000,1000)]*64
        total=sum(a*b for a,b in items)
        line=buyer+('|VIP|' if vip else '|STD|')+','.join(f'{a}*{b}' for a,b in items)
        cases.append((line,(buyer,vip,len(items),total)))
    cases += [(s,None) for s in ('','quit','patch v0 v1 arg','a|STD|99','x|OTHER|20*1','x|VIP|-1*3','y|VIP|3*0',
             'x|STD|1000001*1','z|VIP|abc*1','y|STD|' + ','.join(['17*1']*65),'z|VIP|17*4,','w|STD|1*1001')]
    rng.shuffle(cases)
    data=''.join(s+'\n' for s,_ in cases).encode()
    stats=[]
    for version,den in [('v0',10),('v1',4),('v2',10)]:
        start=time.perf_counter_ns()
        proc=subprocess.run([*cli,'stream','orders',version,'app.quote'],input=data,capture_output=True,cwd=root,timeout=120,check=True)
        elapsed=(time.perf_counter_ns()-start)/1e6
        rows=[json.loads(l) for l in proc.stdout.splitlines()]
        end=rows.pop()
        require(end['rows']==len(cases)==len(rows) and end['rejected']==12,end)
        digest=hashlib.sha256()
        for (line,valid),r in zip(cases,rows):
            if valid is None:
                require(not r['ok'] and r['code'] in ('E_ASSERT','E_BOUNDS','E_NUMERIC'),(line,r))
                continue
            name,vip,count,total=valid
            discount=total//den if vip else 0
            expected=dict(customer=name,tier='Member' if vip else 'Regular',count=count,gross=total,
                          discount=discount,payable=total-discount)
            require(r['version']==version and r['backend']=='verify' and r['value']==expected,(line,r))
            digest.update(json.dumps(r['value'],sort_keys=True).encode()+b'\n')
        stats.append(dict(version=version,valid=1000,invalid=12,ms=elapsed,output_sha256=digest.hexdigest()))
    require(stats[0]['output_sha256']==stats[2]['output_sha256']!=stats[1]['output_sha256'],stats)
    result=dict(exe_sha256=hashlib.sha256(EXE.read_bytes()).hexdigest(),seed=6229,
                stream=stats,compiled=[len(good['compiled']),len(back['compiled'])],
                reused=[len(good['reused']),len(back['reused'])],
                static_reused=[good['static_reused'],back['static_reused']],evidence_match=True)
    print(json.dumps(result))
    (root/'summary.json').write_text(json.dumps(result,indent=2)+'\n',encoding='utf8')

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('new',type=Path)
    bench(p.parse_args().new.resolve())
