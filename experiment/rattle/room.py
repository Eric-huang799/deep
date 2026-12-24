"""Second benchmark profile. Allow an intermediate fixed-size fallback in AnTT value tables."""
import argparse,hashlib,json
from pathlib import Path


def digest(data):
    return hashlib.sha256(data).hexdigest()


def prepare(root):
    item="crates/antt-values/src/raw.rs"
    file=root/"antt"/item
    first=json.loads((root/"patches.json").read_text(encoding="utf8"))[item]["after"]
    original=file.read_bytes()
    if digest(original)!=first:
        raise ValueError("expected host adapter's first profile")
    old=b"some.or_else(|| all(most)).or_else(|| all(few))"
    if original.count(old)!=1:
        raise ValueError("unexpected table allocation layout")
    update=original.replace(old,b"""// Windows: cannot extend a mapping in place. Try a fixed 128 MiB
        // room before the existing small fallback. Keep power-of-two lengths.
        some.or_else(|| all(most))
            .or_else(|| all(most.min(1 << 24)))
            .or_else(|| all(most.min(1 << 23)))
            .or_else(|| all(few))""")
    meta={"file":item,"before":first,"after":digest(update)}
    (root/"room.json").write_text(json.dumps(meta,indent=2)+"\n",encoding="utf8")
    file.write_bytes(update)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tree",type=Path)
    args=parser.parse_args()
    prepare(args.tree)
