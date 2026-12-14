"""Two held SSE calls, one excess prompt, then fresh progress on the same daemon."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import queue
import sqlite3
import subprocess
import sys
import tempfile
import threading

from benchmark_foreground import END, EXPECTED, ROLE, TEXT, first_line
from first_inference import KEY, ROOT, TOKEN


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


class Gate(ThreadingHTTPServer):
    # server_close joins handlers before we check the final call count.
    daemon_threads = False

    def __init__(self):
        super().__init__(("127.0.0.1", 0), HeldCompletion)
        self.release = threading.Event()
        self.arrivals = queue.Queue()
        self.errors = queue.Queue()

    def handle_error(self, request, client_address):
        self.errors.put("fixture handler failed")


class HeldCompletion(BaseHTTPRequestHandler):
    timeout = 5

    def log_message(self, *_):
        pass

    def do_POST(self):
        size = int(self.headers.get("Content-Length", "0"))
        require(0 < size <= 65_536, "invalid request length")
        body = json.loads(self.rfile.read(size))
        require(self.path == "/chat/completions" and body["model"] == "demo"
                and body["stream"] is True and self.headers.get("Authorization") == f"Bearer {KEY}",
                "wrong fixture request")
        tag = body["messages"][-1]["content"]
        self.server.arrivals.put(tag)
        if tag in ("slot-a", "slot-b"):
            require(self.server.release.wait(30), "fixture hold deadline")
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        self.wfile.write(ROLE + TEXT + END)


def exercise(cli, root, origin, peer):
    def prompt(tag):
        return subprocess.run(
            [cli, "prompt", "--endpoint", origin, "--token-env", "NORTH_DAEMON_TOKEN", tag],
            env={"NORTH_DAEMON_TOKEN": TOKEN}, cwd=root, capture_output=True, timeout=35,
        )

    def success(result):
        require(result.returncode == 0 and result.stdout == EXPECTED, "prompt did not complete")

    with ThreadPoolExecutor(max_workers=3) as pool:
        try:
            held = [pool.submit(prompt, tag) for tag in ("slot-a", "slot-b")]
            arrivals = {peer.arrivals.get(timeout=8) for _ in held}
            require(arrivals == {"slot-a", "slot-b"}, "expected two distinct held requests")
            excess = pool.submit(prompt, "excess").result(timeout=8)
            require(excess.returncode == 1 and not excess.stdout, "unexpected excess prompt result")
            # The current adapter exposes Limit as BackendFailure, not a typed busy response.
            require(excess.stderr.strip() == b"north: RAEP request rejected: BackendFailure",
                    f"unexpected rejection category: {excess.stderr[:120]!r}")
            require(peer.arrivals.empty() and peer.errors.empty(), "excess reached provider")
            require(all(not task.done() for task in held), "held execution terminated early")
        finally:
            peer.release.set()
        for task in held:
            success(task.result())
        success(prompt("after-release"))
        require(peer.arrivals.get(timeout=2) == "after-release", "unexpected provider request")


def serve(target, root, peer):
    db = root / "state.sqlite"
    config = root / "north.json"
    config.write_text(json.dumps(dict(
        listen="127.0.0.1:0", database=str(db), principal="capacity", scope="fixture",
        parallelism=2, recovery_bound=16,
        provider=dict(provider="fixture", model="demo", selection={"mode": "explicit"},
                      base_url=f"http://127.0.0.1:{peer.server_port}/",
                      route="chat/completions", credential_env="NORTH_PROVIDER_KEY"))))
    cli = target / "north"
    with subprocess.Popen([cli, "service", "run", "--config", config], cwd=root,
                          env={"NORTH_DAEMON_TOKEN": TOKEN, "NORTH_PROVIDER_KEY": KEY},
                          stdout=subprocess.DEVNULL, stderr=subprocess.PIPE) as daemon:
        try:
            exercise(cli, root, first_line(daemon), peer)
        finally:
            daemon.terminate()
            try:
                daemon.wait(timeout=10)
            except subprocess.TimeoutExpired:
                daemon.kill()
                raise
        require(daemon.returncode == 0, "unclean daemon shutdown")
    # Read only after exit: the production SQLite adapter owns the file exclusively.
    with sqlite3.connect(f"{db.as_uri()}?mode=ro", uri=True) as audit:
        rows = audit.execute("SELECT state, count(*) FROM executions GROUP BY state").fetchall()
        require(rows == [("completed", 3)], "unexpected durable admission or missing completion")
        require(audit.execute("PRAGMA integrity_check").fetchone() == ("ok",), "invalid store")


def verify(target):
    if sys.platform != "linux":
        print("SKIP: foreground saturation witness requires Linux")
        return
    with Gate() as peer, tempfile.TemporaryDirectory(prefix="north-capacity-") as path:
        server = threading.Thread(target=peer.serve_forever, args=(0.05,), daemon=True)
        server.start()
        try:
            serve(target, Path(path), peer)
        finally:
            peer.release.set()
            peer.shutdown()
            server.join(timeout=5)
    require(peer.errors.empty() and peer.arrivals.empty(), "fixture errors or extra POST")
    print("PASS: 2 held, excess rejected (BackendFailure), 1 fresh after release; "
          "3 fixture POSTs and 3 settled executions")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", type=Path, default=ROOT / "target/debug")
    verify(parser.parse_args().target.resolve())
