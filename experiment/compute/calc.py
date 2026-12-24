import sys
import time

def net(p):
    d = p // 30
    if p >= 60000:
        d = p // 12
    return p - d - (p * 17 + 5000) // 10000

def direct(seed, count):
    p = seed
    total = 0
    for _ in range(count):
        p = (p * 73 + 41) % 100003
        d = p // 30
        if p >= 60000:
            d = p // 12
        total += p - d - (p * 17 + 5000) // 10000
    return total

def split(seed, count):
    p = seed
    total = 0
    for _ in range(count):
        p = (p * 73 + 41) % 100003
        total += net(p)
    return total

def run(seed):
    t = time.perf_counter_ns()
    result = fn(seed, count)
    ns = time.perf_counter_ns() - t
    print('{"value":%d,"ns":%d}' % (result,ns), flush=True)

fn = {'direct':direct, 'split':split}[sys.argv[1]]
count = int(sys.argv[2])
if len(sys.argv) == 4:
    run(int(sys.argv[3]))
else:
    for line in sys.stdin:
        run(int(line))
