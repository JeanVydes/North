"""Linux serial foreground witness. Build --locked first. Emits one JSON report.

A cold sample starts a new daemon/database, NOT a cold OS. Warm calls still
start new CLI processes and connections. Never contacts a live model.
"""

import argparse
from collections import Counter
from hashlib import sha256
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import math
import os
from pathlib import Path
import platform
import re
import select
import sqlite3
import subprocess
import sys
import tempfile
import threading
from time import monotonic_ns as now, sleep

from first_inference import ROOT, KEY, TOKEN

EXPECTED = "café 🧭".encode()
DEADLINE = 15
BATCH = 20  # 1 cold + 1 warmup + 20 < 32 sessions, even without reclamation.


def event(choices, **extra):
    body = dict(id="witness", object="chat.completion.chunk", created=1234,
                model="demo", choices=choices, **extra)
    return ("data: " + json.dumps(body, ensure_ascii=False) + "\n\n").encode()


def chunk(delta, finish=None):
    return event([dict(index=0, delta=delta, finish_reason=finish)])


ROLE = chunk({"role": "assistant"})
TEXT = chunk({"content": "café "}) + chunk({"content": "🧭"})
END = chunk({}, "stop") + event([], usage=dict(prompt_tokens=3, completion_tokens=2,
                                                total_tokens=5)) + b"data: [DONE]\n\n"


class Peer(BaseHTTPRequestHandler):
    timeout = 5

    def log_message(self, *_):
        pass

    def do_POST(self):
        try:
            size = int(self.headers.get("Content-Length", "0"))
            if not 0 < size <= 65_536:
                raise ValueError
            data = self.rfile.read(size)
            received = now()
            body = json.loads(data)
            tag = body["messages"][-1]["content"]
            if (self.path != "/chat/completions" or body["model"] != "demo"
                    or body["stream"] is not True or tag not in self.server.records
                    or self.headers.get("Authorization") != f"Bearer {KEY}"):
                raise ValueError
            row = self.server.records[tag]
            row["calls"] += 1
            if row["calls"] != 1:
                raise ValueError
            row.update(received=received, request_bytes=size)
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            self.wfile.write(ROLE)
            if self.server.delay:
                sleep(self.server.delay / 1000)
            row["send"] = now()
            self.wfile.write(TEXT)
            row["end_send"] = now()
            self.wfile.write(END)
        except (ValueError, KeyError, IndexError, OSError, TypeError):
            self.server.errors += 1
            self.close_connection = True


def first_line(proc):
    limit = now() + DEADLINE * 10**9
    buf = b""
    while len(buf) < 4096 and now() < limit:
        if not select.select([proc.stderr], [], [], max(0, (limit - now()) / 1e9))[0]:
            break
        part = os.read(proc.stderr.fileno(), 4096)
        if not part:
            break
        buf += part
        match = re.search(rb"^northd: ready (http://127\.0\.0\.1:[0-9]+)\n", buf, re.M)
        if match:
            return match[1].decode()
    raise RuntimeError("daemon_not_ready")


def run_call(cli, root, origin, peer, phase):
    tag = f"witness-{len(peer.records):05d}"
    row = dict(tag=tag, phase=phase, calls=0)
    peer.records[tag] = row
    args = [cli, "prompt", "--endpoint", origin, "--token-env", "NORTH_DAEMON_TOKEN", tag]
    row["start"] = now()
    with subprocess.Popen(args, env={"NORTH_DAEMON_TOKEN": TOKEN}, cwd=root,
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, bufsize=0) as p:
        output = bytearray()
        limit = row["start"] + DEADLINE * 10**9
        try:
            while len(output) <= len(EXPECTED):
                remaining = (limit - now()) / 1e9
                if remaining <= 0 or not select.select([p.stdout], [], [], remaining)[0]:
                    raise TimeoutError
                block = os.read(p.stdout.fileno(), 64)
                if not block:
                    break
                if not output:
                    row["first"] = now()
                output.extend(block)
            if len(output) > len(EXPECTED):
                row["error"] = "oversize"
                p.kill()
            row["exit"] = p.wait(timeout=max(0, (limit - now()) / 1e9))
        except (TimeoutError, subprocess.TimeoutExpired):
            p.kill()
            p.wait(timeout=5)
            row["error"] = "deadline"
        finally:
            row.update(stop=now(), output_bytes=len(output))
            if p.poll() is None:
                p.kill()
    if "error" not in row:
        if row["exit"]:
            row["error"] = "cli_failed_after_text" if output else "cli_failed"
        elif output != EXPECTED:
            row["error"] = "wrong_output"
        elif row["calls"] != 1 or "end_send" not in row:
            row["error"] = "provider_count_or_stream"
        else:
            row["ns"] = dict(
                cli_to_fixture=row["received"] - row["start"],
                fixture_to_text=row["send"] - row["received"],
                text_to_stdout=row["first"] - row["send"],
                ttft=row["first"] - row["start"],
                end_send_to_exit=row["stop"] - row["end_send"],
                cli_total=row["stop"] - row["start"],
            )
    return row


def batch(target, peer, count, run):
    with tempfile.TemporaryDirectory(prefix="north-bench-") as directory:
        root = Path(directory)
        db = root / "state.sqlite"
        config = root / "north.json"
        config.write_text(json.dumps(dict(
            listen="127.0.0.1:0", database=str(db), principal="bench", scope="local",
            parallelism=2, recovery_bound=16,
            provider=dict(provider="fixture", model="demo", selection={"mode": "explicit"},
                          base_url=f"http://127.0.0.1:{peer.server_port}/",
                          route="chat/completions", credential_env="NORTH_PROVIDER_KEY"))))
        cli = target / "north"
        env = {"NORTH_DAEMON_TOKEN": TOKEN, "NORTH_PROVIDER_KEY": KEY}
        start = now()
        with subprocess.Popen([cli, "service", "run", "--config", config], cwd=root,
                              env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE) as p:
            try:
                origin = first_line(p)
                run.update(ready_ns=now() - start, initial_db_bytes=db.stat().st_size)
                for phase in ["cold", "warmup"] + ["warm"] * count:
                    row = run_call(cli, root, origin, peer, phase)
                    if "error" in row:
                        break  # do not reuse uncertain state
                status = Path(f"/proc/{p.pid}/status").read_text()
                high = re.search(r"^VmHWM:\s+(\d+) kB$", status, re.M)
                run["daemon_peak_kib"] = int(high[1]) if high else None
            finally:
                stop = now()
                if p.poll() is None:
                    p.terminate()
                else:
                    run["error"] = "early_exit"
                try:
                    run["exit"] = p.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    p.kill()
                    p.wait(timeout=5)
                    run["error"] = "forced_shutdown"
                run["shutdown_ns"] = now() - stop
        run["final_db_bytes"] = db.stat().st_size
        with sqlite3.connect(f"{db.as_uri()}?mode=ro", uri=True) as audit:
            if audit.execute("PRAGMA integrity_check").fetchone() != ("ok",):
                run["error"] = "integrity"
        if run.get("exit") != 0:
            run.setdefault("error", "shutdown_failed")


def summary(rows, phase):
    samples = [r for r in rows if r["phase"] == phase]
    ok = [r["ns"] for r in samples if "ns" in r and r["calls"] == 1]
    stats = {}
    if ok:
        for key in ok[0]:
            values = sorted(sample[key] for sample in ok)
            stats[key] = {f"p{q}": values[math.ceil(q * len(values) / 100) - 1]
                          for q in (50, 95, 99)}
    elapsed = sum(s["cli_total"] for s in ok)
    return dict(attempted=len(samples), successes=len(ok), nearest_rank_ns=stats,
                successes_per_cli_second=len(ok) * 1e9 / elapsed if elapsed else None,
                output_bytes_per_cli_second=len(EXPECTED) * len(ok) * 1e9 / elapsed if elapsed else None,
                errors=Counter(r.get("error", "provider_count") for r in samples
                               if "ns" not in r or r["calls"] != 1))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", type=Path, default=ROOT / "target/release")
    parser.add_argument("--samples", type=int, default=100, choices=range(1, 501), metavar="1..500")
    parser.add_argument("--delay-ms", type=int, default=0, choices=range(0, 201), metavar="0..200")
    args = parser.parse_args()
    target = args.target.resolve()

    def git(*cmd):
        return subprocess.check_output(["git", *cmd], cwd=ROOT, timeout=5).decode().strip()

    files = [target / "north", target / "northd", ROOT / "Cargo.lock", Path(__file__)]
    cpu = re.search(r"^model name\s*:\s*(.+)$", Path("/proc/cpuinfo").read_text(), re.M)
    report = dict(command=sys.argv, cpu_model=cpu[1] if cpu else None,
                  python=platform.python_version(), source_head=git("rev-parse", "HEAD"), dirty=bool(git("status", "--porcelain")),
                  target=str(target), platform=platform.platform(), cpu_count=os.cpu_count(),
                  hashes={f.name: sha256(f.read_bytes()).hexdigest() for f in files},
                  requested_warm=args.samples, delay_ms=args.delay_ms, parallelism=2,
                  backend="SQLite, fresh DB per daemon; loopback WS + explicit SSE fixture",
                  clock="monotonic_ns", runs=[], limits=[
                      "serial, fresh CLI per call; cold daemon is not a cold OS",
                      "ready log, not authenticated readiness; new connection each prompt",
                      "rates use summed successful CLI durations, not saturated throughput",
                      "combined process/transport/store timing, not isolated North or SDK costs",
                      "nearest-rank p99 is maximum for n<100; no capacity or live-provider claims",
                      "source_head identifies checkout, not provenance of prebuilt binaries"])
    with HTTPServer(("127.0.0.1", 0), Peer) as peer:
        peer.records, peer.errors, peer.delay = {}, 0, args.delay_ms
        t = threading.Thread(target=peer.serve_forever, args=(0.05,), daemon=True)
        t.start()
        try:
            for offset in range(0, args.samples, BATCH):
                run = dict(first_call=len(peer.records))
                report["runs"].append(run)
                try:
                    batch(target, peer, min(BATCH, args.samples - offset), run)
                except (OSError, RuntimeError, subprocess.TimeoutExpired, sqlite3.Error) as error:
                    run["error"] = type(error).__name__
                if run.get("error") or peer.errors:
                    break
        finally:
            peer.shutdown()
            t.join(timeout=6)
        rows = list(peer.records.values())
        report.update(rows=rows, peer_errors=peer.errors,
                      phases={name: summary(rows, name) for name in ("cold", "warmup", "warm")})
        print(json.dumps(report, sort_keys=True))
        return int(bool(peer.errors or any(r.get("error") for r in report["runs"])
                        or any(s["errors"] for s in report["phases"].values())
                        or report["phases"]["warm"]["successes"] != args.samples))


if __name__ == "__main__":
    raise SystemExit(main())
