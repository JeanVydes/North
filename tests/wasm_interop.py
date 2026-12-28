#!/usr/bin/env python3
"""Real Rust <-> compiled WASM interoperability witness for North + RAEP.

Builds `north-domain-wasm` for `wasm32-unknown-unknown`, generates `wasm-bindgen`
glue, runs `@north/domain` unit tests, launches a real loopback cookie-auth
`northd` example behind a same-origin HTTP+WebSocket proxy, and executes the
compiled WASM client inside headless Google Chrome.
"""
import functools
import http.client
import json
import mimetypes
import os
import re
import select
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TOKEN = "north-wasm-interop-fixture-token-000001"
CHROME = shutil.which("google-chrome") or shutil.which("chromium") or shutil.which("chromium-browser")

HTML = r"""<!doctype html>
<html><head><meta charset="utf-8"><title>North WASM Interop</title></head>
<body><pre id="result">PENDING</pre>
<script type="module">
const out = document.getElementById("result");
let step = "init";
let seen = [];
const setResult = async (obj) => {
  out.textContent = JSON.stringify(obj);
  try {
    await fetch("/__result", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(obj),
    });
  } catch (_) {}
};
window.addEventListener("unhandledrejection", (e) => setResult({ ok: false, step, error: "unhandledrejection: " + String(e.reason) }));
try {
  // 1. Wrong bearer must fail with 401 before opening any WebSocket.
  const bad = await fetch("/raep/v3/session", {
    method: "POST",
    credentials: "include",
    headers: { authorization: "Bearer wrong-token-value-1234567890" },
  });
  if (bad.status !== 401) throw new Error("expected 401 for bad bearer, got " + bad.status);

  // 2. Valid bearer mints HttpOnly; SameSite=Strict session cookie.
  const mint = await fetch("/raep/v3/session", {
    method: "POST",
    credentials: "include",
    headers: { authorization: "Bearer __TOKEN__" },
  });
  if (mint.status !== 201) throw new Error("expected 201 for cookie mint, got " + mint.status);
  const mintBody = await mint.json();
  if (typeof mintBody.expires_at_millis !== "number") throw new Error("missing expires_at_millis");

  // 3. Load real compiled wasm-bindgen module and connect via cookie-only WS URL.
  const mod = await import("/pkg/north_domain_wasm.js");
  await mod.default("/pkg/north_domain_wasm_bg.wasm");
  const wsUrl = "ws://" + location.host + "/raep/v3/ws";
  const client = await mod.NorthWasmClient.connect(wsUrl, 1048576, 5000);
  if (client.domain_name !== "north.domain" || client.domain_version !== "2") {
    throw new Error("unexpected domain: " + client.domain_name + "@" + client.domain_version);
  }

  const nextResponse = async (reqId) => {
    while (true) {
      const f = await client.next_frame();
      if (!f) throw new Error("closed waiting for response " + reqId);
      const kind = f.kind;
      const json = f.frame_json;
      const ack = f.ack_token;
      if (kind === "deliver" && ack) await client.confirm_processed(ack);
      if (!json) continue;
      const parsed = JSON.parse(json);
      if (parsed.header?.metadata?.request === reqId) {
        return parsed.message;
      }
    }
  };

  // 4. Discover, Attach (Create), Submit, receive streamed deltas + terminal, FIFO ACK.
  step = "discover";
  const dId = await client.send_request(JSON.stringify({ type: "request.discover", payload: {} }));
  const dResp = await nextResponse(dId);
  if (dResp.type !== "response.discovery") throw new Error("expected response.discovery, got " + JSON.stringify(dResp));
  if (!dResp.payload?.agents?.length) throw new Error("expected at least one agent in discovery: " + JSON.stringify(dResp));
  const agentId = dResp.payload.agents[0].agent.id;
  if (agentId !== "north") throw new Error("expected north agent in discovery, got " + agentId);

  step = "attach";
  const aId = await client.send_request(JSON.stringify({
    type: "request.attach",
    payload: {
      after: null,
      target: { create: { kind: "service" } },
      access: "acquire_controller",
      invocation: "inv-wasm-attach-1",
    },
  }));
  const aResp = await nextResponse(aId);
  if (aResp.type !== "response.attached") throw new Error("expected response.attached, got " + JSON.stringify(aResp));
  const attachment = aResp.payload.attachment;

  step = "submit";
  const sId = await client.send_request(JSON.stringify({
    type: "request.submit",
    payload: {
      attachment,
      invocation: "inv-wasm-submit-1",
      message: { role: "user", parts: [{ type: "text", text: "ping from chrome wasm" }] },
    },
  }));
  const sResp = await nextResponse(sId);
  if (sResp.type !== "response.accepted") throw new Error("expected response.accepted, got " + JSON.stringify(sResp));
  const execId = sResp.payload.execution;

  step = "events";
  let text = "";
  let ackCount = 0;
  let sawTerminal = false;
  while (!sawTerminal) {
    const f = await client.next_frame();
    if (!f) throw new Error("closed before terminal");
    if (f.kind === "deliver") {
      if (!f.ack_token) throw new Error("deliver missing ack_token");
      const parsed = JSON.parse(f.frame_json);
      const ev = parsed.message;
      seen.push(ev?.type);
      if (ev?.type === "event.message" && ev.payload?.execution === execId) {
        const val = ev.payload?.value;
        if (val?.kind === "stream" && val?.payload?.event === "text_delta") {
          text += val.payload.text;
        }
      }
      if (ev?.type === "event.execution" && ev.payload?.execution_id === execId) {
        const obs = ev.payload?.observation;
        if (obs?.kind === "lifecycle" && obs?.value?.phase === "settled") {
          if (obs?.value?.outcome?.status !== "completed") {
            throw new Error("expected completed outcome, got " + JSON.stringify(obs));
          }
          sawTerminal = true;
        }
      }
      await client.confirm_processed(f.ack_token);
      ackCount += 1;
    } else if (f.kind === "gap" || f.kind === "replay_expired" || f.kind === "interrupted") {
      throw new Error("unexpected recovery state: " + f.kind);
    }
  }
  step = "close";
  await client.close();
  if (text !== "hello-from-wasm") throw new Error("unexpected streamed text: " + JSON.stringify(text));
  await setResult({ ok: true, domain: client.domain_name + "@" + client.domain_version, text, ackCount });
} catch (err) {
  await setResult({ ok: false, step, seen, error: String(err && err.stack ? err.stack : err) });
}
</script></body></html>
"""


def pipe_sockets(a: socket.socket, b: socket.socket):
    try:
        while True:
            readable, _, _ = select.select([a, b], [], [], 10.0)
            if not readable:
                break
            for s in readable:
                data = s.recv(65536)
                if not data:
                    return
                (b if s is a else a).sendall(data)
    except OSError:
        pass
    finally:
        for s in (a, b):
            try:
                s.close()
            except OSError:
                pass


def make_proxy_handler(pkg_dir: Path, upstream_port: int, html_bytes: bytes, done: threading.Event, result_box: list):
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_):
            pass

        def _serve_bytes(self, code: int, ctype: str, data: bytes):
            self.send_response(code)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(data)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(data)

        def do_POST(self):
            if self.path == "/__result":
                length = int(self.headers.get("Content-Length", "0"))
                body = self.rfile.read(length) if length else b"{}"
                result_box.append(body.decode("utf-8", errors="replace"))
                done.set()
                return self._serve_bytes(204, "text/plain", b"")
            if self.path.startswith("/raep/v3/"):
                length = int(self.headers.get("Content-Length", "0"))
                body = self.rfile.read(length) if length else b""
                conn = http.client.HTTPConnection("127.0.0.1", upstream_port, timeout=10)
                fwd = {k: v for k, v in self.headers.items() if k.lower() not in ("host", "connection")}
                fwd["Host"] = f"127.0.0.1:{upstream_port}"
                conn.request("POST", self.path, body=body, headers=fwd)
                resp = conn.getresponse()
                data = resp.read()
                self.send_response(resp.status)
                for k, v in resp.getheaders():
                    if k.lower() in ("transfer-encoding", "connection", "content-length"):
                        continue
                    self.send_header(k, v)
                self.send_header("Content-Length", str(len(data)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(data)
                conn.close()
                return
            self._serve_bytes(404, "text/plain", b"not found")

        def do_GET(self):
            if self.path == "/" or self.path == "/index.html":
                return self._serve_bytes(200, "text/html; charset=utf-8", html_bytes)
            if self.path.startswith("/pkg/"):
                name = Path(self.path[len("/pkg/"):]).name
                target = pkg_dir / name
                if target.is_file():
                    ctype = "application/wasm" if name.endswith(".wasm") else (
                        "text/javascript; charset=utf-8" if name.endswith(".js") else
                        (mimetypes.guess_type(name)[0] or "application/octet-stream")
                    )
                    return self._serve_bytes(200, ctype, target.read_bytes())
                return self._serve_bytes(404, "text/plain", b"missing asset")
            if self.path.startswith("/raep/v3/ws") and self.headers.get("Upgrade", "").lower() == "websocket":
                upstream = socket.create_connection(("127.0.0.1", upstream_port), timeout=10)
                raw = [f"GET {self.path} HTTP/1.1\r\n"]
                for k, v in self.headers.items():
                    if k.lower() == "host":
                        raw.append(f"Host: 127.0.0.1:{upstream_port}\r\n")
                    else:
                        raw.append(f"{k}: {v}\r\n")
                raw.append("\r\n")
                upstream.sendall("".join(raw).encode("latin-1"))
                self.connection.setblocking(True)
                upstream.setblocking(True)
                pipe_sockets(self.connection, upstream)
                self.close_connection = True
                return
            self._serve_bytes(404, "text/plain", b"not found")

    return Handler


def main() -> int:
    if not CHROME:
        print("ERROR: headless chrome/chromium not found", file=sys.stderr)
        return 2
    subprocess.run(["node", "--test", str(ROOT / "packages/north-domain/tests/adapter.test.ts")], check=True)
    subprocess.run(
        ["cargo", "+1.94.0", "build", "--locked", "-p", "north-domain-wasm", "--release", "--target", "wasm32-unknown-unknown"],
        cwd=ROOT, check=True,
    )
    subprocess.run(
        ["cargo", "build", "--locked", "-p", "north-daemon", "--example", "wasm_interop_server"],
        cwd=ROOT, check=True,
    )
    wasm_path = ROOT / "target/wasm32-unknown-unknown/release/north_domain_wasm.wasm"
    server_bin = ROOT / "target/debug/examples/wasm_interop_server"

    with tempfile.TemporaryDirectory(prefix="north-wasm-interop-") as tmp:
        pkg_dir = Path(tmp) / "pkg"
        subprocess.run(
            ["wasm-bindgen", "--target", "web", "--out-dir", str(pkg_dir), str(wasm_path)],
            check=True,
        )
        # Pick proxy port first so Origin matches the page served to Chrome.
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            proxy_port = s.getsockname()[1]
        origin = f"http://127.0.0.1:{proxy_port}"

        env = {**os.environ, "NORTH_WASM_ORIGIN": origin, "NORTH_DAEMON_TOKEN": TOKEN, "NORTH_WASM_LISTEN": "127.0.0.1:0"}
        daemon = subprocess.Popen([str(server_bin)], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        try:
            ready_line = daemon.stderr.readline().strip()
            m = re.match(r"northd: ready http://127\.0\.0\.1:(\d+)", ready_line)
            if not m:
                raise RuntimeError(f"daemon failed to start: {ready_line!r} stderr={daemon.stderr.read()!r}")
            upstream_port = int(m.group(1))
            html_bytes = HTML.replace("__TOKEN__", TOKEN).encode("utf-8")
            done = threading.Event()
            result_box = []
            httpd = ThreadingHTTPServer(("127.0.0.1", proxy_port), make_proxy_handler(pkg_dir, upstream_port, html_bytes, done, result_box))
            thread = threading.Thread(target=httpd.serve_forever, daemon=True)
            thread.start()
            chrome = None
            try:
                user_data = Path(tmp) / "chrome-profile"
                chrome = subprocess.Popen(
                    [
                        CHROME, "--headless=new", "--no-sandbox", "--disable-gpu",
                        "--disable-dev-shm-usage", f"--user-data-dir={user_data}",
                        f"{origin}/",
                    ],
                    stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                )
                if not done.wait(timeout=25):
                    raise RuntimeError(f"timed out waiting for browser result; chrome_rc={chrome.poll()}")
                result_text = result_box[0]
                print("WASM_INTEROP_RESULT:", result_text)
                payload = json.loads(result_text)
                if not payload.get("ok"):
                    raise RuntimeError(f"WASM interop failed: {payload}")
                print(f"PASS: Rust<->WASM Chrome interop ok (domain={payload['domain']}, text={payload['text']}, ackCount={payload['ackCount']})")
                return 0
            finally:
                if chrome is not None:
                    chrome.terminate()
                    try:
                        chrome.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        chrome.kill()
                httpd.shutdown()
                httpd.server_close()
        finally:
            daemon.terminate()
            try:
                daemon.wait(timeout=5)
            except subprocess.TimeoutExpired:
                daemon.kill()


if __name__ == "__main__":
    raise SystemExit(main())
