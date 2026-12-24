"""Cross-check the same official fixtures with the direct AnTT CLI. No timing claims."""
from pathlib import Path
import argparse,concurrent.futures,csv,hashlib,json,os,subprocess

def verify(exe,tree,corpus,output):
    folder=tree/'antt/fixtures'
    with corpus.open(encoding='utf8') as file:
        rows=list(csv.DictReader(file))
    if len(rows)!=2293:raise ValueError('incomplete corpus')
    def check(row):
        f=folder/row['file']
        if hashlib.sha256(f.read_bytes()).hexdigest()!=row['sha256']:raise ValueError(f.name)
        flags=['--allow-axioms',row['axioms']] if row['axioms'] else []
        p=subprocess.run([exe,'check','--no-cache','-j','1',*flags,row['file']],cwd=folder,capture_output=True,timeout=35,env=dict(os.environ,TERM='dumb'))
        return row['file'],p.returncode
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        codes=dict(pool.map(check,rows))
    summary={'binary':hashlib.sha256(exe.read_bytes()).hexdigest(),'total':len(rows),'mismatches':[],'rechecks':[]}
    for r in rows:
        entry=[r['file'],r['truth'],codes[r['file']]]
        if codes[r['file']]!=int(r['truth']=='reject'):
            summary['mismatches'].append(entry)
        if r['agree']=='0':
            summary['rechecks'].append(entry)
    output.write_text(json.dumps(summary,indent=2)+'\n',encoding='utf8')
    print(len(summary['mismatches']),len(summary['rechecks']))

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('exe',type=Path)
    p.add_argument('tree',type=Path)
    p.add_argument('corpus',type=Path)
    p.add_argument('output',type=Path)
    a=p.parse_args()
    verify(a.exe.resolve(),a.tree.resolve(),a.corpus,a.output)
