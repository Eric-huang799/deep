"""Deterministic, executable settlement workload for Deep 0.5.0 (Python 3.9+).

generate(path) writes the full source tree. expected({...}) computes its answer
without invoking Deep. None of the .deep source files contain padding comments.
"""
import argparse
from functools import lru_cache
import hashlib
import json
from pathlib import Path
import re

GLOBAL = "tariff.policy.rate"
ROOT = "network"
BOOK = 80
MAX_DELTA = 999


def _size(leaves, items):
    if not (1 <= leaves <= 128 and 1 <= items <= 800):
        raise ValueError("leaves must be 1..128 and items must be 1..800")


def target(i=0, shop=0):
    if not (0 <= i < 800 and 0 <= shop < 128):
        raise ValueError("order index or shop index out of range")
    return f"shop{shop:03d}.book{i//BOOK:02d}.line{i:03d}"


def _split(name):
    match = re.fullmatch(r"shop([0-9]{3})\.book([0-9]{2})\.line([0-9]{3})", name)
    if not match:
        raise ValueError("unknown editable order " + name)
    shop, book, i = map(int, match.groups())
    if name != target(i, shop):
        raise ValueError("order does not belong to book")
    return shop, book, i


def graph(leaves=128):
    """Insertion order is topological. Pairwise fan-in is not required."""
    _size(leaves, 1)
    zones = min(8, leaves)
    groups = (leaves + 15) // 16
    g = {"tariff": ()}
    for z in range(zones):
        g[f"zone{z:02d}"] = ("tariff",)
    shops = [f"shop{s:03d}" for s in range(leaves)]
    for s, name in enumerate(shops):
        g[name] = ("tariff", f"zone{s%zones:02d}")
    for k in range(groups):
        g[f"ledger{k:02d}"] = tuple(shops[16*k:16*k+16])
        g[f"reserve{k:02d}"] = tuple(shops[k::groups])
    g[ROOT] = tuple(n for n in g if n.startswith(("ledger", "reserve")))
    return g


def _order(s, i):
    # Shared fixture data only. The interpreter and Python reference use
    # different algorithms for rounding, discounts, and aggregation.
    x = s * 800 + i
    return (x % 4, 1 + (29*x + 13) % 23, 1000 + (7919*x + 1777) % 50000,
            100 + (83*x + 7) % 1500, (7*x + 17) % 11,
            10 + (47*x + 9) % 300, 1 + (61*x + 23) % 499)


def body(name, delta=0):
    """Replacement body including braces. Negative delta is a rejection test."""
    if not isinstance(delta, int) or isinstance(delta, bool) or delta > MAX_DELTA:
        raise ValueError("expected an integer adjustment <= 999")
    if delta < 0:
        return "{\n    return -1;\n}"
    if name == GLOBAL:
        return "{\n    return " + str(650 + delta) + ";\n}"
    s, _, i = _split(name)
    kind, qty, unit, cut, lane, risk, fee = _order(s, i)
    if kind == 0:
        statements = [
            f"let qty = {qty};",
            f"let unit = {unit};",
            "let gross = qty * unit;",
            f"let rebate = rule.bps(gross, {cut});",
            "let net = gross - rebate;",
            f"let freight = rule.delivery(qty, {lane});",
            "let tax = rule.bps(net, rate);",
            "let due = net + freight + tax;",
            f"let hold = rule.bps(due, {risk});",
            "let payout = due - hold;",
        ]
    elif kind == 1:
        statements = [
            f"let packs = {qty};",
            f"let wholesale = {unit};",
            "let gross = packs * wholesale;",
            f"let discount = rule.tier(packs, {cut});",
            "let net = gross - rule.bps(gross, discount);",
            f"let shipping = rule.delivery(packs, {lane});",
            "let taxable = net + shipping;",
            "let levy = rule.bps(taxable, rate);",
            f"let insurance = rule.bps(gross, {risk});",
            "let payout = taxable + levy + insurance;",
        ]
    elif kind == 2:
        statements = [
            f"let seats = {qty};",
            f"let price = {unit};",
            "let annual = seats * price;",
            f"let renewal = rule.bps(annual, {cut});",
            "let base = annual - renewal;",
            f"let service = seats * {lane + 12};",
            "let taxable = base + service;",
            "let tax = rule.bps(taxable, rate);",
            f"let processing = rule.bps(base, {risk});",
            "let payout = taxable + tax - processing;",
        ]
    else:
        statements = [
            f"let units = {qty};",
            f"let price = {unit};",
            "let value = units * price;",
            f"let tier = rule.tier(units, {cut});",
            "let credit = rule.bps(value, tier);",
            "let net = value - credit;",
            f"let packing = rule.delivery(units, {lane});",
            f"let escrow = rule.bps(net, {risk});",
            "let tax = rule.bps(net, rate);",
            "let payout = net + packing + tax - escrow;",
        ]
    statements.append(f"return payout + {fee + delta};")
    return "{\n    " + "\n    ".join(statements) + "\n}"


def _balanced(terms):
    if len(terms) == 1:
        return terms[0]
    mid = len(terms) // 2
    return "(" + _balanced(terms[:mid]) + " + " + _balanced(terms[mid:]) + ")"


def module(name, changes=None, items=800):
    """Exact LF module owning the named function, with any sibling edits."""
    _size(1, items)
    changes = changes or {}
    if name in (GLOBAL, "tariff.policy"):
        return ("module policy;\n\nfn rate() -> I64\n"
                "    ensures result >= 650 && result <= 1649;\n"
                + body(GLOBAL, changes.get(GLOBAL, 0)) + "\n")
    if name.count(".") == 1:
        name += f".line{int(name[-2:]) * BOOK:03d}"
    s, book, i = _split(name)
    if i >= items:
        raise ValueError("order index outside generated shop")
    rows = [f"module book{book:02d};\n"]
    calls = []
    for k in range(book*BOOK, min((book+1)*BOOK, items)):
        fn = target(k, s)
        implement = body(fn, changes.get(fn, 0))
        rows.append(f"fn line{k:03d}(rate: I64) -> I64\n"
                    f"    ensures result > 0 && result < 5000000;\n{implement}\n")
        calls.append(f"line{k:03d}(rate)")
    rows.append("fn total(rate: I64) -> I64 {\n    return " + _balanced(calls) + ";\n}")
    return "\n".join(rows) + "\n"


RULES = """module rule;

fn bps(amount: I64, basis: I64) -> I64
    requires amount >= 0 && basis >= 0 && basis <= 10000;
{
    return (amount * basis + 5000) / 10000;
}

fn delivery(qty: I64, lane: I64) -> I64 {
    let cartons = (qty + 3) / 4;
    return 75 + (45 + lane * 4) * cartons;
}

fn tier(qty: I64, standard: I64) -> I64 {
    if qty >= 16 { return standard + 200; }
    if qty >= 8 { return standard + 75; }
    return standard;
}
"""


def _rounded(amount, bps):
    quotient, remainder = divmod(amount*bps, 10000)
    return quotient + int(remainder >= 5000)


def _price(s, i, rate):
    kind, n, unit, cut, lane, risk, fee = _order(s, i)
    full = n * unit
    if kind in (1, 3):
        cut += (0, 75, 200)[min(2, n//8)]
    net = full - _rounded(full, cut)
    delivery = 75 + (lane+lane+lane+lane+45) * (1 + (n-1)//4)
    if kind == 2:
        delivery = (lane+12)*n
    before_tax = net + delivery
    levy = _rounded(before_tax if kind in (1, 2) else net, rate)
    payment = before_tax + levy
    if kind == 1:
        return payment + _rounded(full, risk) + fee
    return payment - _rounded(payment if kind == 0 else net, risk) + fee


@lru_cache(maxsize=4096)
def _subtotal(shop, items, rate):
    return sum(_price(shop, k, rate) for k in range(items))


def _oracle(leaves, items, tariff, adjustments):
    result = {"tariff": tariff}
    for z in range(min(8, leaves)):
        result[f"zone{z:02d}"] = _rounded(tariff, 500 + z*100)
    gross = 0
    reserves = 0
    groups = (leaves+15)//16
    for s in range(leaves):
        rate = tariff + result[f"zone{s%min(8,leaves):02d}"]
        amount = _subtotal(s, items, rate) + adjustments.get(s, 0)
        result[f"shop{s:03d}"] = amount
        gross += amount
    for k in range(groups):
        result[f"ledger{k:02d}"] = sum(result[f"shop{s:03d}"]
                                       for s in range(k*16, min(k*16+16, leaves)))
        reserve = _rounded(sum(result[f"shop{s:03d}"] for s in range(k, leaves, groups)),
                           25 + k*5)
        result[f"reserve{k:02d}"] = reserve
        reserves += reserve
    result[ROOT] = gross + reserves
    return result


def values(changes=None, leaves=128, items=800):
    """Python integer reference for all packages under valid adjustments."""
    _size(leaves, items)
    changes = changes or {}
    adjustments = {}
    for name, delta in changes.items():
        if type(delta) is not int or not 0 <= delta <= MAX_DELTA:
            raise ValueError("oracle needs valid adjustments 0..999")
        if name != GLOBAL:
            s, _, i = _split(name)
            if s >= leaves or i >= items:
                raise ValueError("change not in project")
            adjustments[s] = adjustments.get(s, 0) + delta
    return _oracle(leaves, items, 650+changes.get(GLOBAL, 0), adjustments)


def expected(changes=None, leaves=128, items=800):
    return values(changes, leaves, items)[ROOT]


def _files(name, deps, items, low, high):
    generated = {}
    if name == "tariff":
        generated["policy"] = module(GLOBAL)
        expr = "policy.rate()"
    elif name.startswith("zone"):
        scale = 500 + int(name[-2:]) * 100
        expr = f"(deps.tariff() * {scale} + 5000) / 10000"
    elif name.startswith("shop"):
        shop = int(name[-3:])
        books = (items+BOOK-1)//BOOK
        generated["rule"] = RULES
        for i in range(books):
            generated[f"book{i:02d}"] = module(target(i*BOOK, shop), items=items)
        grouped = _balanced([f"book{i:02d}.total(rate)" for i in range(books)])
        generated["app"] = ("module app;\n\nfn main() -> I64 {\n"
                            f"    let rate = deps.tariff() + deps.{deps[1]}();\n"
                            f"    return {grouped};\n}}\n")
        expr = None
    else:
        expr = _balanced([f"deps.{d}()" for d in deps])
        if name.startswith("reserve"):
            expr = f"({expr} * {25 + int(name[-2:])*5} + 5000) / 10000"
    if expr is not None:
        generated["app"] = f"module app;\n\nfn main() -> I64 {{\n    return {expr};\n}}\n"
    generated["checks"] = ("module checks;\n\nfn test_range() -> Bool {\n"
                           "    let value = app.main();\n"
                           f"    return value >= {low} && value <= {high};\n}}\n")
    return generated


def generate(root, leaves=128, items=800):
    """Create a new workspace. Return JSON-ready source metrics and oracle value."""
    _size(leaves, items)
    tree = graph(leaves)
    root = Path(root)
    if root.exists() and (not root.is_dir() or any(root.iterdir())):
        raise FileExistsError("provide a fresh, empty output location")
    root.mkdir(parents=True, exist_ok=True)
    low = values(None, leaves, items)
    high = _oracle(leaves, items, 650+MAX_DELTA, {s: MAX_DELTA*items for s in range(leaves)})
    specs = [" ".join(("package", name, *deps)) for name, deps in tree.items()]
    manifest = "\n".join(specs + [f"root {ROOT}"]) + "\n"
    (root/"deep.ws").write_bytes(manifest.encode("ascii"))
    digest = hashlib.sha256(manifest.encode("ascii"))
    functions = modules = size = biggest = lines = code = orders = statements = 0
    for name, deps in tree.items():
        folder = root/"packages"/name
        folder.mkdir(parents=True)
        pkg_size = pkg_functions = 0
        sources = _files(name, deps, items, low[name], high[name])
        for mod in sorted(sources):
            text = sources[mod]
            file = folder/(mod+".deep")
            raw = text.encode("ascii")
            if len(raw) > 256*1024:
                raise ValueError("single-module byte limit exceeded")
            file.write_bytes(raw)
            digest.update(file.relative_to(root).as_posix().encode("ascii") + b"\0")
            digest.update(raw + b"\0")
            pkg_size += len(raw)
            modules += 1
            pkg_functions += text.count("\nfn ")
            lines += text.count("\n")
            code += sum(line.strip() not in ("", "{", "}") and not line.lstrip().startswith("//")
                        for line in text.splitlines())
            if mod.startswith("book"):
                parts = text.split("\nfn line")[1:]
                orders += len(parts)
                statements += sum(part.split("\n}", 1)[0].split("\n{\n", 1)[1].count(";")
                                  for part in parts)
        if pkg_size+len(deps)*128 > 512*1024 or pkg_functions+len(deps) > 1024:
            raise ValueError("package too large for Deep worker")
        biggest = max(biggest, pkg_size)
        functions += pkg_functions
        size += pkg_size
    if orders != leaves*items or statements != 11*orders:
        raise ValueError("unintended order shape")
    return dict(leaves=leaves, items=items, packages=len(tree),
                package_edges=sum(map(len, tree.values())), modules=modules, functions=functions,
                lines=lines, code_lines=code, business_functions=orders, business_statements=statements,
                source_bytes=size, max_package_bytes=biggest, source_sha256=digest.hexdigest(),
                root_value=low[ROOT])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--leaves", type=int, default=128, help="1..128 shops")
    parser.add_argument("--items", type=int, default=800, help="1..800 invoices per shop")
    opt = parser.parse_args()
    print(json.dumps(generate(opt.root, opt.leaves, opt.items), indent=2))
