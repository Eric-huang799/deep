"""Whole graph verification in new processes on the same generated inputs."""
import argparse
import hashlib
import json
from pathlib import Path
import statistics
import subprocess
import tempfile
import time
import mega_gen as model

root = Path(__file__).resolve().parents[1]


def main(old, out):
    tools = [old.resolve(), root / 'deep.exe']
    out.mkdir(parents=True)
    values = model.values()
    measurements = [[], []]
    events = []
    hashes = []
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        repos = [Path(tmp)/str(i) for i in range(2)]
        for exe, repo in zip(tools, repos):
            hashes.append(model.generate(repo)['source_sha256'])
            init = json.loads(subprocess.check_output([exe, 'ws', 'init', repo, 'v0']))
            if init['values'] != values or hashes[-1] != hashes[0]:
                raise ValueError('unequal sources or values')
        for j in range(-1, 10):
            for i in ([0, 1] if j % 2 == 0 else [1, 0]):
                start = time.perf_counter_ns()
                line = subprocess.check_output([tools[i], 'ws', 'run', repos[i], 'v0'])
                elapsed = (time.perf_counter_ns() - start)/1e6
                result = json.loads(line)
                if result['values'] != values or result['verified'] != 154:
                    raise ValueError('whole graph values differ')
                events.append(dict(round=j, tool=i, ms=elapsed, reply=result))
                if j >= 0:
                    measurements[i].append(elapsed)
    summary = dict(source_sha256=hashes[0], exe_sha256=[hashlib.sha256(t.read_bytes()).hexdigest() for t in tools],
                   pairs=10, median_ms=list(map(statistics.median, measurements)),
                   faster=sum(b<a for a,b in zip(*measurements)))
    (out/'summary.json').write_text(json.dumps(summary, indent=2)+'\n', encoding='utf8')
    (out/'events.jsonl').write_text(''.join(json.dumps(e, separators=(',',':'))+'\n' for e in events), encoding='utf8')
    print(json.dumps(summary))


if __name__ == '__main__':
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('old', type=Path)
    p.add_argument('out', type=Path)
    a = p.parse_args()
    main(a.old, a.out)
