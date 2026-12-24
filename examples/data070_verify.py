"""Compare a typed inventory stream with an independent Python calculation."""
import argparse
import hashlib
import json
from pathlib import Path
import random
import shutil
import string
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
SEED = 70919
ASCII_UPPER = str.maketrans(string.ascii_lowercase, string.ascii_uppercase)


def require(ok, message):
    if not ok:
        raise ValueError(str(message)[:500])


def cases():
    rng = random.Random(SEED)
    samples = []
    for i in range(1000):
        site = rng.choice(["北京", "St Mary's", "München", '"A"', "🐼"])
        goods = []
        amounts = {}
        for j in range(64 if i < 4 else rng.randint(1, 14)):
            sku = f"sku{j}" if not i else rng.choice([
                "part-x", "PART-X", "bolt", "螺母", "ß", "Æ", "a b", '"item"', "x\\y", "🧷"])
            n = rng.choice([0, 1_000_000, rng.randint(1, 999_999)])
            goods.append(f" {sku} : {n} ")
            key = sku.translate(ASCII_UPPER)
            amounts[key] = amounts.get(key, 0) + n
        expected = [{"key": k, "value": v} for k, v in sorted(amounts.items())]
        samples.append((" | ".join([site, *goods]), {"ok": {"key": site, "value": expected}}))
    for line, reason, index in [
        ("", "missing warehouse or items", 0),
        ("|sku:1", "missing warehouse or items", 0),
        ("Depot", "missing warehouse or items", 0),
        ("Depot|sku", "missing SKU or separator", 1),
        ("Depot|sku:1|  :0", "empty SKU", 2),
        ("Depot|sku:0|x:2|y:bad", "invalid quantity", 3),
        ("Depot|x:9223372036854775808", "invalid quantity", 1),
        ("Depot|x:10|y:-1", "quantity outside range", 2),
        ("Depot|x:1000001", "quantity outside range", 1),
    ]:
        samples.append((line, {"err": {"key": reason, "value": index}}))
    # A capacity error is a failed invocation, not a user-defined business error.
    samples.append(("Depot" + "|sku:1" * 65, None))
    rng.shuffle(samples)
    return samples


def verify(exe):
    inputs = cases()
    script = HERE / "data070.deep"
    data = "".join(line + "\n" for line, _ in inputs).encode()
    output = hashlib.sha256()
    with tempfile.TemporaryDirectory(prefix="deep-inventory-") as root:
        root = Path(root)
        shutil.copyfile(script, root / script.name)
        (root / "app.deep").write_text(
            "module app; fn main() -> Import {return data070.main();}", encoding="ascii")
        (root / "checks.deep").write_text(
            'module checks;fn test_ok()->Bool{return data070.total("a|x:4|X:2")==6;}',
            encoding="ascii")
        cmd = [str(exe), "--compact"]
        init = subprocess.run([*cmd, "init", ".", "s0"], cwd=root, capture_output=True, timeout=30)
        require(init.returncode == 0 and json.loads(init.stdout)["ok"], init.stdout)
        run = subprocess.run([*cmd, "stream", ".", "s0", "data070.ingest"],
                             cwd=root, input=data, capture_output=True, timeout=120)
        require(run.returncode == 0, run.stdout[-400:])
        rows = [json.loads(line) for line in run.stdout.splitlines()]
        end = rows.pop()
        require(len(rows) == end["rows"] == len(inputs) and end["rejected"] == 1, end)
        for (line, expected), row in zip(inputs, rows):
            if expected is None:
                require(not row["ok"] and row["code"] == "E_BOUNDS", row)
            else:
                require(row["ok"] and row["backend"] == "verify" and row["version"] == "s0"
                        and row["value"] == expected, (line, expected, row))
            result = row["value"] if row["ok"] else row["code"]
            output.update(json.dumps(result, sort_keys=True).encode() + b"\n")
    return dict(exe_sha256=hashlib.sha256(exe.read_bytes()).hexdigest(),
                source_sha256=hashlib.sha256(script.read_bytes()).hexdigest(), seed=SEED,
                input_sha256=hashlib.sha256(data).hexdigest(), output_sha256=output.hexdigest(),
                rows=len(inputs), valid=sum(1 for _, v in inputs if v and "ok" in v),
                business_errors=sum(1 for _, v in inputs if v and "err" in v),
                rejected=end["rejected"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=HERE.parent / "deep.exe")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    result = verify(args.exe.resolve())
    if args.out:
        with args.out.open("x", encoding="utf8") as file:
            print(json.dumps(result, indent=2), file=file)
    print(json.dumps(result))
