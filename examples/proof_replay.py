"""Recheck Deep 0.7.0 example proof reports with fresh VM + Native invocations.
Python 3.10+, no packages. From the distribution: python -B examples/proof_replay.py
"""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parent.parent


def require(condition, extra):
    if not condition:
        raise RuntimeError(str(extra))


def item_text(item):
    return json.dumps(item, ensure_ascii=True, separators=(',', ':'))


def run(exe):
    source = ROOT / 'examples/proof/billing.deep'

    def command(op, name, *args):
        proc = subprocess.run([exe, op, source, name, *args], capture_output=True, timeout=30)
        data = json.loads(proc.stdout)
        require(proc.returncode == (0 if data['ok'] else 1), data)
        return data

    def check(name):
        proof = command('prove', name)['static_proof']
        require(proof['status'] == 'proved', proof)
        vm = proof['vm_replay']
        trace = ''.join(item_text(s) + '\n' for s in proof['vm_samples'])
        require(hashlib.sha256(trace.encode('ascii')).hexdigest() == vm['sha256'], vm)
        seen = set()
        counts = {True: 0, False: 0}
        for sample in proof['vm_samples']:
            args = sample['args']
            require(tuple(args) not in seen, args)
            seen.add(tuple(args))
            in_box = any(
                len(box) == len(args) and all(a <= x <= b for x, (a, b) in zip(args, box))
                for box in proof['input_regions']
            )
            require(in_box == sample['accepted'], sample)
            counts[in_box] += 1
            receipt = command('call', name, *(item_text(x) for x in args))
            if in_box:
                require(receipt['ok'] and receipt['backend'] == 'verify', receipt)
                require(receipt['value'] == sample['value'], receipt)
                if name == 'pages':
                    require(receipt['value'] == (args[0] + 9) // 10, receipt)
                elif name == 'reserve':
                    amount = args[0] if args[1] else (args[0] + 12) // 25
                    require(receipt['value'] == amount, receipt)
                elif name == 'counted':
                    require(receipt['value'] == args[0], receipt)
                elif name == 'band':
                    require(receipt['value'] == {-2:-5, -1:-10, 1:10, 2:5}[args[0]], receipt)
            else:
                require(not receipt['ok'] and receipt['code'] == 'E_REQUIRES', receipt)
        require((vm['checked'], vm['excluded']) == (counts[True], counts[False]), vm)
        if name == 'counted':
            require(vm['mode']=='all_reported_inputs' and vm['checked']==6, vm)
            require(proof['loop_invariants'][0]['iterations']==[0,5], proof)
        elif name == 'band':
            require(vm['mode'] == 'all_reported_inputs', vm)
            require(seen.issuperset({(-2,), (-1,), (1,), (2,)}), seen)
        else:
            require(vm['mode'] == 'sample', vm)
        return vm

    results = {name: check(name) for name in ['pages', 'reserve', 'band', 'counted']}
    unknown = command('prove', 'by_two')['static_proof']
    require((unknown['status'], unknown['reason']) == ('unknown', 'unsupported_loop'), unknown)
    return dict(binary=hashlib.sha256(exe.read_bytes()).hexdigest(),
                source=hashlib.sha256(source.read_bytes()).hexdigest(),
                verified=results, unknown=unknown['reason'])


if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--exe', type=Path, default=ROOT / 'deep.exe')
    ap.add_argument('--out', type=Path)
    opt = ap.parse_args()
    data = json.dumps(run(opt.exe.resolve(strict=True)), indent=2)
    if opt.out:
        with opt.out.open('x', encoding='utf-8') as target:
            target.write(data + '\n')
    print(data)
