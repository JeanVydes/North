import assert from "node:assert/strict";
import test from "node:test";
import {
  NORTH_DOMAIN_IDENTITY,
  NorthWasmError,
  createNorthDomainAdapter,
  parseWasmError,
} from "../src/index.ts";
import type { NorthWasmModule } from "../src/index.ts";

test("NORTH_DOMAIN_IDENTITY matches north.domain@2", () => {
  assert.deepEqual(NORTH_DOMAIN_IDENTITY, { name: "north.domain", version: "2" });
});

test("parseWasmError converts JSON { kind, message } into NorthWasmError", () => {
  const err = parseWasmError(JSON.stringify({ kind: "domain_mismatch", message: "bad domain" }));
  assert.ok(err instanceof NorthWasmError);
  assert.equal(err.name, "NorthWasmError");
  assert.equal(err.kind, "domain_mismatch");
  assert.equal(err.message, "bad domain");
  const fallback = parseWasmError(JSON.stringify({ kind: "unknown_kind", message: "weird" }));
  assert.equal(fallback.name, "NorthWasmError");
  assert.equal(fallback.kind, "transport");
});

test("createNorthDomainAdapter retries after transient load failure and wraps errors", async () => {
  let attempts = 0;
  let closed = 0;
  const fakeModule: NorthWasmModule = {
    async default() {},
    NorthWasmClient: {
      async connect() {
        return {
          domain_name: "north.domain",
          domain_version: "2",
          async send_request() {
            throw JSON.stringify({ kind: "protocol", message: "invalid request" });
          },
          async next_frame() {
            return undefined;
          },
          async close() {
            closed += 1;
          },
        };
      },
    },
  };
  const adapter = createNorthDomainAdapter(async () => {
    attempts += 1;
    if (attempts === 1) {
      throw new Error("transient load error");
    }
    return fakeModule;
  });

  await assert.rejects(
    () =>
      adapter.connect({
        httpBaseUrl: "http://127.0.0.1:8080",
        wsUrl: "ws://127.0.0.1:8080/raep/v3/ws",
      }),
    (err: unknown) => err instanceof NorthWasmError && err.kind === "transport",
  );
  const client = await adapter.connect({
    httpBaseUrl: "http://127.0.0.1:8080",
    wsUrl: "ws://127.0.0.1:8080/raep/v3/ws",
  });
  assert.equal(attempts, 2);
  await assert.rejects(
    () => client.sendRequest({ invalid: true }),
    (err: unknown) => err instanceof NorthWasmError && err.kind === "protocol",
  );
  assert.equal(await client.nextEvent(), null);
  await client[Symbol.asyncDispose]();
  assert.equal(closed, 1);
});
