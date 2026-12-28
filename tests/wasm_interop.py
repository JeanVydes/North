#!/usr/bin/env python3
"""Real Rust <-> public TypeScript SDK <-> WASM browser interop witness.

Exercises the FULL public path inside headless Google Chrome:
  RaepClient.connect() -> createNorthDomainAdapter() -> north-domain-wasm -> northd

Transpiles `@raep/client` and `@north/domain` TypeScript sources on the fly with
Node's built-in `stripTypeScriptTypes` (zero npm installs) so Chrome loads the
exact authoritative SDK files without duplicating them.
"""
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
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RAEP_CLIENT_SRC = Path(
    os.environ.get("RAEP_CLIENT_DIR", str(ROOT.parent / "Raep/packages/raep-client/src"))
)
NORTH_DOMAIN_SRC = ROOT / "packages/north-domain/src"
TOKEN = "north-wasm-interop-fixture-token-000001"
CHROME = shutil.which("google-chrome") or shutil.which("chromium") or shutil.which("chromium-browser")

STRIP_JS = r"""
import { stripTypeScriptTypes } from "node:module";
import fs from "node:fs";
import path from "node:path";
const [raepDir, northDir, outDir] = process.argv.slice(1);
for (const [sub, srcDir] of [["raep", raepDir], ["north", northDir]]) {
  const dest = path.join(outDir, sub);
  fs.mkdirSync(dest, { recursive: true });
  for (const name of fs.readdirSync(srcDir)) {
    if (!name.endsWith(".ts")) continue;
    const raw = fs.readFileSync(path.join(srcDir, name), "utf8");
    const stripped = stripTypeScriptTypes(raw, { mode: "strip" })
      .replaceAll('from "./errors.ts"', 'from "./errors.js"')
      .replaceAll('from "./types.ts"', 'from "./types.js"')
      .replaceAll('from "./generated.ts"', 'from "./generated.js"')
      .replaceAll('from "./index.ts"', 'from "./index.js"')
      .replaceAll('from "@raep/client"', 'from "../raep/index.js"');
    fs.writeFileSync(path.join(dest, name.replace(/\.ts$/, ".js")), stripped);
  }
}
"""

HTML = r"""<!doctype html>
<html><head><meta charset="utf-8"><title>North Public SDK WASM Interop</title></head>
<body><pre id="result">PENDING</pre>
<script type="module">
const out = document.getElementById("result");
let step = "init";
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
  const { RaepClient, RaepClientError, closeCookieSession } = await import("/sdk/raep/index.js");
  const { createNorthDomainAdapter, NorthWasmError } = await import("/sdk/north/index.js");

  const adapter = createNorthDomainAdapter(async () => {
    const mod = await import("/pkg/north_domain_wasm.js");
    return { ...mod, default: () => mod.default("/pkg/north_domain_wasm_bg.wasm") };
  });

  // 1. Pre-aborted AbortSignal must reject before minting or opening WS.
  step = "pre-abort";
  const ac = new AbortController();
  ac.abort();
  let abortOk = false;
  try {
    await RaepClient.connect({ endpoint: location.origin, token: "__TOKEN__", domain: adapter, signal: ac.signal });
  } catch (err) {
    abortOk = err instanceof NorthWasmError || err instanceof RaepClientError || err?.name === "AbortError";
  }
  if (!abortOk) throw new Error("expected abort error");

  // 2. Wrong bearer must fail with 401 unauthorized via RaepClient.connect.
  step = "bad-bearer";
  let bad401 = false;
  try {
    await RaepClient.connect({
      endpoint: location.origin,
      token: "wrong-token-value-1234567890",
      domain: adapter,
    });
  } catch (err) {
    bad401 = err instanceof RaepClientError && err.kind === "unauthorized" && err.status === 401;
  }
  if (!bad401) throw new Error("expected 401 unauthorized");

  // 3. Full public path: RaepClient.connect -> createNorthDomainAdapter -> WASM -> northd.
  step = "connect";
  const client = await RaepClient.connect({
    endpoint: location.origin,
    token: "__TOKEN__",
    domain: adapter,
    maxFrameBytes: 1048576,
    connectTimeoutMs: 5000,
  });
  if (client.domain.name !== "north.domain" || client.domain.version !== "2") {
    throw new Error("unexpected domain: " + client.domain.name + "@" + client.domain.version);
  }

  // Buffer sequenced deliveries that race ahead of responses so nothing is dropped or prematurely ACKed.
  const earlyDeliveries = [];
  const nextResponse = async (reqId) => {
    while (true) {
      const delivery = await client.nextDelivery();
      if (!delivery) throw new Error("closed waiting for response " + reqId);
      if (delivery.ackToken !== undefined) {
        earlyDeliveries.push(delivery);
        continue;
      }
      const frame = delivery.event;
      if (frame.header?.metadata?.request === reqId) return frame.message;
    }
  };

  step = "discover";
  const dId = await client.sendRequest({ type: "request.discover", payload: {} });
  const dResp = await nextResponse(dId);
  if (dResp.type !== "response.discovery") throw new Error("expected response.discovery: " + JSON.stringify(dResp));
  if (dResp.payload.agents[0]?.agent?.id !== "north") throw new Error("missing north agent");

  step = "attach";
  const aId = await client.sendRequest({
    type: "request.attach",
    payload: {
      after: null,
      target: { create: { kind: "service" } },
      access: "acquire_controller",
      invocation: "inv-chrome-attach-1",
    },
  });
  const aResp = await nextResponse(aId);
  if (aResp.type !== "response.attached") throw new Error("expected response.attached: " + JSON.stringify(aResp));
  const attachment = aResp.payload.attachment;

  step = "submit";
  const sId = await client.sendRequest({
    type: "request.submit",
    payload: {
      attachment,
      invocation: "inv-chrome-submit-1",
      message: { role: "user", parts: [{ type: "text", text: "ping from chrome public sdk" }] },
    },
  });
  const sResp = await nextResponse(sId);
  if (sResp.type !== "response.accepted") throw new Error("expected response.accepted: " + JSON.stringify(sResp));
  const execId = sResp.payload.execution;

  step = "events";
  let text = "";
  let ackCount = 0;
  let checkedOutOfOrder = false;
  let sawTerminal = false;
  while (!sawTerminal) {
    const delivery = earlyDeliveries.length > 0 ? earlyDeliveries.shift() : await client.nextDelivery();
    if (!delivery) throw new Error("closed before terminal");
    if (delivery.ackToken !== undefined) {
      if (!checkedOutOfOrder) {
        checkedOutOfOrder = true;
        let badAckRejected = false;
        try {
          await client.confirmProcessed("999999");
        } catch (err) {
          badAckRejected = err instanceof NorthWasmError && err.kind === "protocol";
        }
        if (!badAckRejected) throw new Error("expected invalid ackToken rejection");
      }
      const ev = delivery.event.message;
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
      await client.confirmProcessed(delivery.ackToken);
      ackCount += 1;
    }
  }
  if (text !== "hello-from-wasm") throw new Error("unexpected text: " + JSON.stringify(text));

  // 4. Slow stream + explicit cancellation.
  step = "cancel";
  const slowId = await client.sendRequest({
    type: "request.submit",
    payload: {
      attachment,
      invocation: "inv-chrome-slow-1",
      message: { role: "user", parts: [{ type: "text", text: "slow-wasm-cancel" }] },
    },
  });
  const slowResp = await nextResponse(slowId);
  if (slowResp.type !== "response.accepted") throw new Error("expected slow accepted");
  const slowExec = slowResp.payload.execution;
  const cId = await client.sendRequest({
    type: "request.cancel",
    payload: { attachment, invocation: "inv-chrome-cancel-1", execution: slowExec },
  });
  const cResp = await nextResponse(cId);
  if (cResp.type !== "response.cancellation_requested") {
    throw new Error("expected cancellation_requested: " + JSON.stringify(cResp));
  }

  // 5. Revoke live cookie session via DELETE /raep/v3/session.
  step = "revoke";
  await closeCookieSession(location.origin);
  await client.close();

  await setResult({
    ok: true,
    domain: client.domain.name + "@" + client.domain.version,
    text,
    ackCount,
    checkedOutOfOrder,
  });
} catch (err) {
  await setResult({ ok: false, step, error: String(err && err.stack ? err.stack : err) });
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


def make_proxy_handler(pkg_dir: Path, sdk_dir: Path, upstream_port: int, html_bytes: bytes, done: threading.Event, result_box: list):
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

        def _forward_http(self, method: str):
            length = int(self.headers.get("Content-Length", "0"))
            body = self.rfile.read(length) if length else b""
            conn = http.client.HTTPConnection("127.0.0.1", upstream_port, timeout=10)
            fwd = {k: v for k, v in self.headers.items() if k.lower() not in ("host", "connection")}
            fwd["Host"] = f"127.0.0.1:{upstream_port}"
            conn.request(method, self.path, body=body, headers=fwd)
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

        def do_DELETE(self):
            if self.path.startswith("/raep/v3/"):
                return self._forward_http("DELETE")
            self._serve_bytes(404, "text/plain", b"not found")

        def do_POST(self):
            if self.path == "/__result":
                length = int(self.headers.get("Content-Length", "0"))
                body = self.rfile.read(length) if length else b"{}"
                result_box.append(body.decode("utf-8", errors="replace"))
                done.set()
                return self._serve_bytes(204, "text/plain", b"")
            if self.path.startswith("/raep/v3/"):
                return self._forward_http("POST")
            self._serve_bytes(404, "text/plain", b"not found")

        def do_GET(self):
            if self.path in ("/", "/index.html"):
                return self._serve_bytes(200, "text/html; charset=utf-8", html_bytes)
            if self.path.startswith("/pkg/"):
                target = pkg_dir / Path(self.path[len("/pkg/"):]).name
                if target.is_file():
                    ctype = "application/wasm" if target.suffix == ".wasm" else (
                        "text/javascript; charset=utf-8" if target.suffix == ".js" else
                        (mimetypes.guess_type(target.name)[0] or "application/octet-stream")
                    )
                    return self._serve_bytes(200, ctype, target.read_bytes())
                return self._serve_bytes(404, "text/plain", b"missing asset")
            if self.path.startswith("/sdk/"):
                rel = self.path[len("/sdk/"):].lstrip("/")
                target = (sdk_dir / rel).resolve()
                if target.is_file() and sdk_dir.resolve() in target.parents:
                    return self._serve_bytes(200, "text/javascript; charset=utf-8", target.read_bytes())
                return self._serve_bytes(404, "text/plain", b"missing sdk")
            if self.path.startswith("/raep/v3/ws") and self.headers.get("Upgrade", "").lower() == "websocket":
                upstream = socket.create_connection(("127.0.0.1", upstream_port), timeout=10)
                raw = [f"GET {self.path} HTTP/1.1\r\n"]
                for k, v in self.headers.items():
                    raw.append(f"Host: 127.0.0.1:{upstream_port}\r\n" if k.lower() == "host" else f"{k}: {v}\r\n")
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
    if not RAEP_CLIENT_SRC.is_dir():
        print(f"ERROR: missing RAEP client dir: {RAEP_CLIENT_SRC}", file=sys.stderr)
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
        sdk_dir = Path(tmp) / "sdk"
        subprocess.run(["wasm-bindgen", "--target", "web", "--out-dir", str(pkg_dir), str(wasm_path)], check=True)
        subprocess.run(["node", "--input-type=module", "-e", STRIP_JS, str(RAEP_CLIENT_SRC), str(NORTH_DOMAIN_SRC), str(sdk_dir)], check=True)

        done = threading.Event()
        result_box = []
        httpd = ThreadingHTTPServer(("127.0.0.1", 0), make_proxy_handler(pkg_dir, sdk_dir, 0, b"", done, result_box))
        proxy_port = httpd.server_address[1]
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
            httpd.RequestHandlerClass = make_proxy_handler(pkg_dir, sdk_dir, upstream_port, html_bytes, done, result_box)
            threading.Thread(target=httpd.serve_forever, daemon=True).start()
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
                if not done.wait(timeout=30):
                    raise RuntimeError(f"timed out waiting for browser result; chrome_rc={chrome.poll()}")
                result_text = result_box[0]
                print("WASM_INTEROP_RESULT:", result_text)
                payload = json.loads(result_text)
                if not payload.get("ok"):
                    raise RuntimeError(f"WASM interop failed: {payload}")
                print(f"PASS: Public SDK Chrome interop ok (domain={payload['domain']}, text={payload['text']}, ackCount={payload['ackCount']})")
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
