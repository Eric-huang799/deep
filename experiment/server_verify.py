"""Run and stop the v0 Rust example on a private, transient loopback socket."""
import argparse
import hashlib
import http.client
import json
from pathlib import Path
import queue
import random
import statistics
import subprocess
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
WAREHOUSE = ROOT / "examples/warehouse"
CLIENT = {"Content-Type": "text/plain; charset=utf-8", "X-Deep-Client": "invoice"}


def check(condition, details):
    if not condition:
        raise ValueError(str(details)[:400])


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def invoices():
    rng = random.Random(70101)
    for i in range(100):
        sku = rng.choice(["item", "🐼", "零件", '"code"', "A\\b", "quit", "Box 1", "sku-"])
        count = rng.randint(1, 1000)
        price = rng.randint(0, 1000000)
        if i == 0:
            count, price = 1000, 1000000
        if i == 1:
            price = 0
        gross = count * price
        reserve = gross // 10
        yield (f" {sku} |{count}|{price}", {"ok": dict(
            sku=sku.upper(), quantity=count, gross=gross,
            reserve=reserve, available=gross-reserve)})
    for line, message in [
        ("broken", "expected SKU|quantity|unit cents"),
        (" |2|3", "invalid SKU"),
        ("a,b|1|2", "invalid SKU"),
        ("part|?|100", "invalid number"),
        ("part|0|100", "out of range"),
        ("part|1001|100", "out of range"),
        ("part|1|1000001", "out of range"),
    ]:
        yield line, {"err": message}


def call(port, *, data=b"box|2|500", path="/invoice", method="POST",
         headers=None, status=200, duplicate_length=False):
    # http.client does not follow redirects or consult proxy settings.
    client = http.client.HTTPConnection("127.0.0.1", port, timeout=8)
    try:
        if duplicate_length:
            client.putrequest(method, path)
            for key, value in CLIENT.items():
                client.putheader(key, value)
            client.putheader("Content-Length", str(len(data)))
            client.putheader("Content-Length", str(len(data)))
            client.endheaders(data)
        else:
            client.request(method, path, data, CLIENT if headers is None else headers)
        response = client.getresponse()
        body = json.loads(response.read())
        check(response.status == status and response.will_close, (response.status, body))
        check(response.getheader("Access-Control-Allow-Origin") is None, "unexpected CORS")
        check(response.getheader("Content-Type") == "application/json", response.getheaders())
        if status != 200:
            check(body == {"ok": False, "status": status}, body)
        return body
    finally:
        client.close()


def verify(exe, server):
    rejected = [
        dict(method="GET", status=404),
        dict(method="OPTIONS", status=404),
        dict(path="/run", status=404),
        dict(path="/invoice?version=v1", status=404),
        dict(headers={**CLIENT, "Host": "127.0.0.1:0"}, status=403),
        dict(headers={**CLIENT, "Origin": "http://127.0.0.1:1"}, status=403),
        dict(headers={**CLIENT, "Sec-Fetch-Site": "cross-site"}, status=403),
        dict(headers={"Content-Type": CLIENT["Content-Type"]}, status=403),
        dict(headers={**CLIENT, "Content-Type": "application/json"}, status=415),
        dict(duplicate_length=True, status=400),
        dict(data=b"hello\nworld", status=400),
        dict(data=b"\xff", status=400),
        dict(data=b"A"*4097, status=413),
        dict(data=b"|"*17, status=422),
        # An unfinished body must hit the server's absolute read deadline.
        dict(headers={**CLIENT, "Content-Length": "12"}, data=b"A", status=408),
    ]
    rows = list(invoices())
    count = len(rows)+len(rejected)+1
    timings = []
    with tempfile.TemporaryDirectory(prefix="deep-loopback-") as tmp:
        repo = Path(tmp) / "project"

        def cli(*args):
            proc = subprocess.run([exe, "--compact", *args], cwd=tmp,
                                  capture_output=True, timeout=30)
            check(proc.returncode == 0, proc.stdout)
            return json.loads(proc.stdout)

        build = cli("pkg", "build", WAREHOUSE, repo, "v0")
        pin = cli("log", repo)["history"][0]["release"]
        for bad_pin, limit in [("0"*64, "1"), (pin, "0"), (pin, "257")]:
            test = subprocess.run([server, exe, repo, bad_pin, limit], cwd=tmp,
                                  capture_output=True, timeout=15)
            check(test.returncode != 0 and not test.stdout, "bad startup accepted")
        with subprocess.Popen([server, exe, repo, pin, str(count)], cwd=tmp,
                              stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE) as proc:
            try:
                answer = queue.Queue()
                reader = threading.Thread(target=lambda: answer.put(proc.stdout.readline()), daemon=True)
                reader.start()
                ready = answer.get(timeout=15)
                reader.join(timeout=1)
                if not ready:
                    raise RuntimeError(proc.stderr.read(600).decode(errors="replace"))
                hello = json.loads(ready)
                port = hello["port"]
                check(hello == dict(host="127.0.0.1", port=port, limit=count, version="v0")
                      and 1 <= port <= 65535, hello)
                for line, expected in rows:
                    t = time.perf_counter_ns()
                    row = call(port, data=line.encode())
                    timings.append((time.perf_counter_ns()-t)/1e6)
                    check(row["ok"] and row["backend"] == "verify" and row["version"] == "v0"
                          and row["value"] == expected, (line, expected, row))
                for i, case in enumerate(rejected):
                    try:
                        call(port, **case)
                    except (OSError, http.client.HTTPException) as error:
                        raise RuntimeError(f"failure checking rejection {i+1}") from error
                # Change only the temporary copy via the CLI. No HTTP route
                # can select a new version or publish a candidate.
                cli("patch", repo, "v0", "v1", "rates.amount", WAREHOUSE / "reduced.body")
                call(port, status=422)
                check(proc.wait(timeout=10) == 0, "server failed to exit cleanly")
                check(not proc.stdout.read() and not proc.stderr.read(), "unexpected server output")
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=4)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait(timeout=4)
        check(cli("audit", repo, "v0")["evidence_match"], "history did not replay")
    return dict(exe_sha256=sha(exe), server_sha256=sha(server),
                warehouse_lock=build["lock_sha256"], project=pin, connections=count,
                valid=100, business_errors=7, other_rejections=len(rejected),
                stale_rejected=True, historical_audit=True, exited=True,
                ipv4_loopback_only=True, startup_rejections=3,
                response_median_ms=round(statistics.median(timings), 4),
                response_p95_ms=round(sorted(timings)[int(.95*len(timings))], 4))


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--exe", type=Path, default=ROOT/"deep.exe")
    p.add_argument("--server", type=Path, default=ROOT/"invoice_server.exe")
    p.add_argument("--out", type=Path)
    args = p.parse_args()
    result = verify(args.exe.resolve(), args.server.resolve())
    if args.out:
        with args.out.open("x", encoding="utf8") as file:
            print(json.dumps(result, indent=2), file=file)
    print(json.dumps(result))
