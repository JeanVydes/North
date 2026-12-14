"""Witness the production daemon and CLI using an isolated deterministic SSE peer."""

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import queue
import select
import signal
import sqlite3
import subprocess
import tempfile
import threading
import time


TOKEN = "north-ci-test-client-credential-only-" * 2
KEY = "north-ci-provider-fixture-only"
ROOT = Path(__file__).resolve().parent.parent
ICR_DATASET_DIGEST = "867096518d6ce86f6364f672e06b6ae2b8f173082cffd4b81b868ce86685d13d"


class ProviderPeer(BaseHTTPRequestHandler):
    calls: queue.Queue = queue.Queue()
    release = threading.Event()

    def log_message(self, *_):
        pass

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        if not (0 < length <= 65_536):
            self.send_error(400)
            return
        body = json.loads(self.rfile.read(length))
        self.calls.put((self.path, self.headers.get("Authorization"), body))
        base = {"id": "provider-witness", "object": "chat.completion.chunk",
                "created": 1234, "model": body["model"]}
        messages = [
            {"choices": [{"index": 0, "delta": {"role": "assistant"}, "finish_reason": None}]},
            {"choices": [{"index": 0, "delta": {"content": "café "}, "finish_reason": None}]},
            {"choices": [{"index": 0, "delta": {"content": "🧭"}, "finish_reason": None}]},
            {"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]},
            {"choices": [], "usage": {"prompt_tokens": 3, "completion_tokens": 2, "total_tokens": 5}},
        ]
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for index, message in enumerate(messages):
            self.wfile.write(("data: " + json.dumps(base | message, ensure_ascii=False)
                              + "\n\n").encode())
            self.wfile.flush()
            if index == 1:
                assert self.release.wait(8), "client did not deliver text before the terminal"
        self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()


def await_ready(process, logs):
    until = time.monotonic() + 15
    while time.monotonic() < until:
        if process.poll() is not None:
            raise RuntimeError(f"daemon exited: {logs.read_text()}")
        for line in logs.read_text().splitlines():
            if line.startswith("northd: ready "):
                return line.removeprefix("northd: ready ")
        time.sleep(0.02)
    raise RuntimeError("daemon readiness deadline")


def provider_selection(icr):
    if not icr:
        return "fixture", "demo", {"mode": "explicit"}
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--offline", "--format-version", "1"],
        cwd=ROOT, timeout=15,
    ))
    package = next(candidate for candidate in metadata["packages"] if candidate["name"] == "icr")
    registry = Path(package["manifest_path"]).parents[2] / "registry"
    assert registry.is_dir(), "locked ICR dataset missing"
    return "openai", "gpt-6.3-astra", {
        "mode": "icr", "registry": str(registry), "digest": ICR_DATASET_DIGEST,
        "request": {"offering": "openai/gpt-6.3-astra", "surface": "openai/chat-completions",
                    "operation": "generation", "conditions": {"execution": [{"mode": "stream"}]},
                    "as_of": "2026-12-14T09:00:00Z"}
    }


def wait_for_text(pipe, expected):
    output = b""
    deadline = time.monotonic() + 5
    while len(output) < len(expected):
        ready, _, _ = select.select([pipe], [], [], max(deadline - time.monotonic(), 0))
        assert ready, "no streaming bytes before provider terminal barrier"
        new = os.read(pipe.fileno(), len(expected) - len(output))
        assert new, "CLI exited before first streamed part"
        output += new
    assert output == expected, output
    return output


def execution_status(origin, model):
    witness = subprocess.run(
        ["cargo", "test", "--locked", "--offline", "-p", "north-cli", "--test",
         "status_wire", "--", "--ignored", "--exact", "execution_status_over_real_daemon"],
        cwd=ROOT, env=os.environ | {
            "NORTH_TEST_STATUS_ORIGIN": origin,
            "NORTH_TEST_STATUS_BEARER": TOKEN,
            "CARGO_TERM_COLOR": "never",
        }, capture_output=True, text=True, timeout=90,
    )
    assert witness.returncode == 0, (witness.stdout, witness.stderr)
    assert "test execution_status_over_real_daemon ... ok" in witness.stdout, witness.stdout
    path, auth, request = ProviderPeer.calls.get_nowait()
    assert path == "/chat/completions" and auth == f"Bearer {KEY}", path
    assert request["model"] == model and request["stream"] is True
    assert request["messages"][-1]["content"] == "status witness"
    assert ProviderPeer.calls.empty(), "typed queries reached the provider"
    print("PASS: real RAEP discovery and execution snapshot, one provider request")


def verify(target, icr, status_peer=False):
    provider, model, selection = provider_selection(icr)
    peer = ThreadingHTTPServer(("127.0.0.1", 0), ProviderPeer)
    server = threading.Thread(target=peer.serve_forever, daemon=True)
    server.start()
    try:
        with tempfile.TemporaryDirectory(prefix="north-e2e-") as temporary:
            root = Path(temporary)
            settings = root / "north.json"
            db = root / "north.sqlite"
            config = {
                "listen": "127.0.0.1:0", "database": str(db), "principal": "ci-owner",
                "scope": "local-ci", "parallelism": 2, "recovery_bound": 16,
                "provider": {"provider": provider, "model": model,
                             "base_url": f"http://127.0.0.1:{peer.server_port}/",
                             "route": "chat/completions",
                             "credential_env": "NORTH_PROVIDER_KEY",
                             "selection": selection}
            }
            settings.write_text(json.dumps(config))
            env = os.environ | {"NORTH_DAEMON_TOKEN": TOKEN, "NORTH_PROVIDER_KEY": KEY}
            if icr:
                invalid = config | {"provider": config["provider"] | {"model": "wrong-model"}}
                wrong = root / "wrong.json"
                wrong.write_text(json.dumps(invalid))
                rejected = subprocess.run(
                    [target / "northd", "--config", wrong], cwd=root, env=env,
                    capture_output=True, timeout=15,
                )
                assert rejected.returncode != 0 and b"binding identity mismatch" in rejected.stderr, rejected
                assert b"ready" not in rejected.stderr and ProviderPeer.calls.empty()
            logs = root / "stderr"
            with logs.open("w") as log:
                process = subprocess.Popen(
                    [target / "north", "service", "run", "--config", settings],
                    cwd=root, env=env, stdout=subprocess.DEVNULL, stderr=log,
                )
                try:
                    origin = await_ready(process, logs)
                    args = [target / "north", "prompt", "--endpoint", origin,
                            "--token-env", "NORTH_DAEMON_TOKEN", "orientation"]
                    denied = subprocess.run(
                        args, env=env | {"NORTH_DAEMON_TOKEN": "wrong" * 13},
                        cwd=root, capture_output=True, timeout=15,
                    )
                    assert denied.returncode != 0 and not denied.stdout, denied
                    assert ProviderPeer.calls.empty(), "rejected peer reached inference"
                    with subprocess.Popen(args, env=env, cwd=root, stdout=subprocess.PIPE,
                                          stderr=subprocess.PIPE) as good:
                        try:
                            first = wait_for_text(good.stdout, "café ".encode())
                        finally:
                            ProviderPeer.release.set()
                        output, error = good.communicate(timeout=15)
                        assert good.returncode == 0, (error, logs.read_text())
                        assert (first + output).decode() == "café 🧭", (first, output)
                    path, auth, request = ProviderPeer.calls.get_nowait()
                    assert path == "/chat/completions" and auth == f"Bearer {KEY}", path
                    assert request["model"] == model and request["stream"] is True
                    assert request["messages"][-1]["content"] == "orientation"
                    assert ProviderPeer.calls.empty(), "observed a duplicate inference"
                    if status_peer:
                        execution_status(origin, model)
                finally:
                    if process.poll() is None:
                        process.send_signal(signal.SIGTERM)
                        try:
                            process.wait(timeout=10)
                        except subprocess.TimeoutExpired:
                            process.kill()
                            process.wait()
                            raise
                assert process.returncode == 0, logs.read_text()
                assert ProviderPeer.calls.empty(), "provider called during drain"
            with sqlite3.connect(f"{db.as_uri()}?mode=ro", uri=True) as audit:
                assert audit.execute("PRAGMA integrity_check").fetchone() == ("ok",)
                assert audit.execute("PRAGMA user_version").fetchone() != (0,)
            assert TOKEN not in logs.read_text() and KEY not in logs.read_text()
            print(f"PASS ({selection['mode']}): real CLI/daemon/RAEP/Norte SDK, deny before send, one streamed request, clean shutdown")
    finally:
        peer.shutdown()
        peer.server_close()
        server.join(timeout=5)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--target", type=Path, default=Path("target/debug"))
    parser.add_argument("--icr", action="store_true")
    parser.add_argument("--status-peer", action="store_true")
    args = parser.parse_args()
    verify(args.target.resolve(), args.icr, args.status_peer)
