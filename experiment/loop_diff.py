from pathlib import Path
import random, json, subprocess
import argparse, hashlib, tempfile

cli = argparse.ArgumentParser(
    description="Differential test of integer loops and inlined expressions against an exact arithmetic reference"
)
cli.add_argument("deep", type=Path)
cli.add_argument("--rounds", type=int, default=30)
cli.add_argument("--seed", type=int, default=818228)
args = cli.parse_args()
exe = args.deep.resolve(strict=True)
if args.rounds < 1:
    cli.error("rounds must be positive")
digest = hashlib.sha256(exe.read_bytes()).hexdigest()
MAX = (1 << 63) - 1
MIN = -(1 << 63)


class Fault(Exception):
    pass


def checked(x):
    if not MIN <= x <= MAX:
        raise Fault("E_OVERFLOW")
    return x


def atom(r):
    v = r.choice(
        [
            "x",
            "y",
            "i",
            1,
            0,
            -1,
            2**31 - 1,
            2**31 + 3,
            r.randint(-(10**11), 10**11),
            r.randint(-500, 500),
            r.randint(2, 2147483647),
        ]
    )
    return str(v), lambda x, y, i: {"x": x, "y": y, "i": i}.get(v, v)


def expr(r, n):
    if not n or r.randint(0, 4) == 0:
        return atom(r)
    la, l = expr(r, n - 1)
    rb, b = expr(r, n - 1)
    op = r.choice(["+", "-", "*", "/", "%"])

    def run(x, y, i):
        a = l(x, y, i)
        c = b(x, y, i)
        if op in "/%":
            if c == 0:
                raise Fault("E_DIV_ZERO")
            if a == MIN and c == -1:
                raise Fault("E_OVERFLOW")
            q = abs(a) // abs(c)
            if (a < 0) != (c < 0):
                q = -q
            return q if op == "/" else a - q * c
        return checked({"+": a + c, "-": a - c, "*": a * c}[op])

    return "(" + la + " " + op + " " + rb + ")", run


def batch(r, root):
    body = []
    data = ["module m;"]
    failed = []
    good = 0
    for j in range(70):
        ea, a = expr(r, 4)
        eb, b = expr(r, 3)
        el, l = expr(r, 2)
        data.append(
            f"fn f{j}(x:I64,y:I64,i:I64)->I64 {{if (i%2==0 || x==y) && i<3 {{return {ea};}} return {eb};}}"
        )
        data.append(
            f"fn g{j}(x:I64,y:I64)->I64 {{var i=0;var v=0;while i<4{{v=v+({el}-f{j}(x,y,i));i=i+1;}}return v;}}"
        )
        for x, y in [
            (r.randint(-100, 100), r.randint(-100, 100)),
            (r.randint(-MAX, MAX), r.randint(-MAX, MAX)),
            (0, 0),
            (1, -1),
        ]:
            try:
                v = 0
                for i in range(4):
                    fun = a if (i % 2 == 0 or x == y) and i < 3 else b
                    v = checked(v + checked(l(x, y, i) - fun(x, y, i)))
            except Fault as f:
                failed.append((j, x, y, f.args[0]))
                continue
            if v != MIN:
                body.append(f"assert g{j}({x},{y})=={v};")
                good += 1
    data += ["fn main()->Bool {"] + body + ["return true;}"]
    src = "\n".join(data)
    (root / "m.deep").write_text(src)
    p = subprocess.run([exe, "run", "m.deep"], cwd=root, capture_output=True)
    res = json.loads(p.stdout)
    if res.get("value") != True or res.get("backend") != "verify" or p.returncode:
        raise RuntimeError(str(res)[:280])
    if len(failed) < 4:
        raise RuntimeError("expected at least four faults in this batch")
    for j, x, y, kind in r.sample(failed, 4):
        p = subprocess.run(
            [exe, "call", "m.deep", "g" + str(j), str(x), str(y)],
            cwd=root,
            capture_output=True,
        )
        result = json.loads(p.stdout)
        if p.returncode != 1 or result.get("code") != kind:
            raise RuntimeError((result, j, x, y, kind))
    return good


rng = random.Random(args.seed)
n = 0
with tempfile.TemporaryDirectory() as tmp:
    for i in range(args.rounds):
        n += batch(rng, Path(tmp))
if hashlib.sha256(exe.read_bytes()).hexdigest() != digest:
    raise RuntimeError("binary changed during execution")
print(
    json.dumps(
        dict(
            seed=args.seed,
            rounds=args.rounds,
            exe_sha256=digest,
            loop_leaf_pairs=70 * args.rounds,
            checked_values=n,
            checked_failures=args.rounds * 4,
        )
    )
)
