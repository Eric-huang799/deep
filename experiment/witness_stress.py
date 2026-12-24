import random,json,subprocess,tempfile,sys
from pathlib import Path
exe = Path(sys.argv[1]).resolve()
seed= random.Random(400)
with tempfile.TemporaryDirectory(dir=Path.cwd()) as tmp:
    d=Path(tmp)
    (d/'app.deep').write_text("module app;fn main()->Pair{return stage.entry(0,native.pair(0,0),true);}")
    (d/'stage.deep').write_text("module stage;fn entry(n:I64,p:Pair,z:Bool)->Pair {let t=3;return calc.guard(n,p,z);}")
    (d/'calc.deep').write_text("""module calc;
fn guard(n:I64,p:Pair,z:Bool)->Pair requires n>=0; ensures result==p; {
    let v=native.second(p);
    var i=n;
    while i>0 { i=i-1; }
    assert z;
    if n==0 {return p;}
    return native.pair(v,native.first(p));
}""")
    (d/'checks.deep').write_text("module checks;fn test_main()->Bool{return app.main()==native.pair(0,0);}")
    p=subprocess.run([exe,"init",".","a"],cwd=d,capture_output=True)
    assert json.loads(p.stdout)['ok'], p.stdout
    procs=[subprocess.Popen([exe,"--backend",backend,"serve","."],cwd=d,stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True) for backend in ["vm","native","verify"]]
    head=(d/'.deep/HEAD').read_bytes()
    for i in range(300):
        code=["E_REQUIRES","E_ASSERT","E_ENSURES"][i%3]
        x,y=[seed.randrange(-2**63,2**63) for _ in range(2)]
        n=seed.randrange(1,45)*(-1 if i%3==0 else 1)
        z=i%3!=1
        (d/'main.body').write_text("{ "+f"return stage.entry({n},native.pair({x},{y}),{str(z).lower()});"+" }")
        for p in procs:
            p.stdin.write("try-patch a app.main main.body\n")
            p.stdin.flush()
        results=[json.loads(p.stdout.readline()) for p in procs]
        assert results.count(results[0])==3, results
        v=results[0]
        assert not v['ok'] and v['code']==code and v['context']=='calc.guard',v
        assert v['counterexample']==dict(function='calc.guard',args=[n,dict(first=x,second=y),z],result=dict(first=y,second=x) if i%3==2 else None),v
        assert (d/'.deep/HEAD').read_bytes()==head
    for p in procs: p.communicate("quit\n")
    print("300 failed candidates x 3 modes: parsed JSON, equal replies, exact witnesses, HEAD unchanged.")
