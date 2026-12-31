#!/usr/bin/env python3
"""Real Node.js <-> public TypeScript SDK <-> WASM <-> northd interop witness.

Exercises BOTH authentication modes against a live loopback `northd` daemon:
  - cookie mode: POST /raep/v3/session -> Set-Cookie -> wsHeaders -> WS upgrade
  - bearer mode: Authorization: Bearer <token> header on WS upgrade (no URL secret)
"""
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RAEP_CLIENT_SRC = Path(
    os.environ.get("RAEP_CLIENT_DIR", str(ROOT.parent / "Raep/packages/raep-client/src"))
)
NORTH_DOMAIN_SRC = ROOT / "packages/north-domain/src"
TOKEN = "north-wasm-node-interop-fixture-token-01"

NODE_SCRIPT = r"""
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

const [raepDir, northDir, pkgDir, endpoint, origin, token] = process.argv.slice(1);
const { RaepClient, RaepClientError, openCookieSession, closeCookieSession } = await import(
  pathToFileURL(path.join(raepDir, "index.js")).href
);
const { createNorthDomainAdapter, NorthWasmError } = await import(
  pathToFileURL(path.join(northDir, "index.js")).href
);

const wasmBytes = fs.readFileSync(path.join(pkgDir, "north_domain_wasm_bg.wasm"));
const adapter = createNorthDomainAdapter(async () => {
  const mod = await import(pathToFileURL(path.join(pkgDir, "north_domain_wasm.js")).href);
  return { ...mod, default: () => mod.default({ module_or_path: wasmBytes }) };
});

async function runMode(auth) {
  // Wrong bearer must fail before opening a usable session.
  await assert.rejects(
    () => RaepClient.connect({ endpoint, token: "wrong-token-value-123456", auth, origin, domain: adapter, connectTimeoutMs: 5000 }),
    (err) => err instanceof RaepClientError || err instanceof NorthWasmError,
  );
  let cookiePair;
  let client;
  if (auth === "cookie") {
    const minted = await openCookieSession(endpoint, token, { origin });
    cookiePair = minted.cookiePair;
    assert.ok(cookiePair, "expected Set-Cookie pair in Node.js");
    client = await RaepClient.connect({
      endpoint,
      origin,
      domain: {
        ...adapter,
        connect: (opts) => adapter.connect({ ...opts, wsHeaders: { cookie: cookiePair, origin } }),
      },
      maxFrameBytes: 1048576,
      connectTimeoutMs: 5000,
    });
  } else {
    client = await RaepClient.connect({
      endpoint,
      token,
      auth,
      origin,
      domain: adapter,
      maxFrameBytes: 1048576,
      connectTimeoutMs: 5000,
    });
  }
  assert.equal(client.domain.name, "north.domain");
  assert.equal(client.domain.version, "3");

  const earlyDeliveries = [];
  const nextResponse = async (reqId) => {
    while (true) {
      const delivery = await client.nextDelivery();
      assert.ok(delivery, `closed waiting for ${reqId}`);
      if (delivery.ackToken !== undefined) {
        earlyDeliveries.push(delivery);
        continue;
      }
      const frame = delivery.event;
      if (frame.header?.metadata?.request === reqId) return frame.message;
    }
  };

  const dId = await client.sendRequest({ type: "request.discover", payload: {} });
  const dResp = await nextResponse(dId);
  assert.equal(dResp.type, "response.discovery");
  assert.equal(dResp.payload.agents[0]?.agent?.id, "north");

  const aId = await client.sendRequest({
    type: "request.attach",
    payload: {
      after: null,
      target: { create: { kind: "service" } },
      access: "acquire_controller",
      invocation: `inv-node-${auth}-attach`,
    },
  });
  const aResp = await nextResponse(aId);
  assert.equal(aResp.type, "response.attached");
  const attachment = aResp.payload.attachment;

  const sId = await client.sendRequest({
    type: "request.submit",
    payload: {
      attachment,
      invocation: `inv-node-${auth}-submit`,
      message: { role: "user", parts: [{ type: "text", text: `ping from node ${auth}` }] },
    },
  });
  const sResp = await nextResponse(sId);
  assert.equal(sResp.type, "response.accepted");
  const execId = sResp.payload.execution;

  let text = "";
  let ackCount = 0;
  let sawTerminal = false;
  while (!sawTerminal) {
    const d = earlyDeliveries.length > 0 ? earlyDeliveries.shift() : await client.nextDelivery();
    assert.ok(d, "closed before terminal");
    if (d.ackToken !== undefined) {
      const ev = d.event.message;
      if (ev?.type === "event.message" && ev.payload?.execution === execId) {
        const val = ev.payload?.value;
        if (val?.kind === "stream" && val?.payload?.event === "text_delta") {
          text += val.payload.text;
        }
      }
      if (ev?.type === "event.execution" && ev.payload?.execution_id === execId) {
        const obs = ev.payload?.observation;
        if (obs?.kind === "lifecycle" && obs?.value?.phase === "settled") {
          assert.equal(obs.value.outcome?.status, "completed");
          sawTerminal = true;
        }
      }
      await client.confirmProcessed(d.ackToken);
      ackCount += 1;
    }
  }
  assert.equal(text, "hello-from-wasm");
  if (auth === "cookie") {
    await closeCookieSession(endpoint, { origin, cookiePair });
  }
  await client.close();
  console.log(`PASS_NODE_MODE mode=${auth} ackCount=${ackCount} text=${text}`);
}

await runMode("cookie");
await runMode("bearer");
"""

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


def main() -> int:
    if not RAEP_CLIENT_SRC.is_dir():
        print(f"ERROR: missing RAEP client dir: {RAEP_CLIENT_SRC}", file=sys.stderr)
        return 2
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
    with tempfile.TemporaryDirectory(prefix="north-wasm-node-") as tmp:
        pkg_dir = Path(tmp) / "pkg"
        sdk_dir = Path(tmp) / "sdk"
        subprocess.run(["wasm-bindgen", "--target", "web", "--out-dir", str(pkg_dir), str(wasm_path)], check=True)
        subprocess.run(["node", "--input-type=module", "-e", STRIP_JS, str(RAEP_CLIENT_SRC), str(NORTH_DOMAIN_SRC), str(sdk_dir)], check=True)
        origin = "http://127.0.0.1:5173"
        env = {**os.environ, "NORTH_WASM_ORIGIN": origin, "NORTH_DAEMON_TOKEN": TOKEN, "NORTH_WASM_LISTEN": "127.0.0.1:0"}
        daemon = subprocess.Popen([str(server_bin)], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        try:
            ready = daemon.stderr.readline().strip()
            m = re.match(r"northd: ready (http://127\.0\.0\.1:\d+)", ready)
            if not m:
                raise RuntimeError(f"daemon failed to start: {ready!r}")
            endpoint = m.group(1)
            subprocess.run(
                ["node", "--input-type=module", "-e", NODE_SCRIPT, str(sdk_dir / "raep"), str(sdk_dir / "north"), str(pkg_dir), endpoint, origin, TOKEN],
                check=True,
                timeout=30,
            )
            print("PASS: Public SDK Node.js interop (cookie + bearer) ok")
            return 0
        finally:
            daemon.terminate()
            try:
                daemon.wait(timeout=5)
            except subprocess.TimeoutExpired:
                daemon.kill()


if __name__ == "__main__":
    raise SystemExit(main())
