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
          async confirm_processed() {},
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

test("explicit post-application confirmation and single-reader guard are enforced", async () => {
  const frames = [
    { frame_json: '{"seq":1}', ack_token: "1" },
    { frame_json: '{"seq":2}', ack_token: "2" },
  ];
  const confirmed: string[] = [];
  let releaseFirst: (() => void) | undefined;
  let seenSignal: AbortSignal | undefined;
  const fakeModule: NorthWasmModule = {
    async default() {},
    NorthWasmClient: {
      async connect(_url, _max, _timeout, signal) {
        seenSignal = signal;
        return {
          domain_name: "north.domain",
          domain_version: "2",
          async send_request() {
            return "req-1";
          },
          async next_frame() {
            if (frames.length === 2) {
              await new Promise<void>((resolve) => {
                releaseFirst = resolve;
              });
            }
            return frames.shift();
          },
          async confirm_processed(token) {
            if (token !== String(confirmed.length + 1)) {
              throw JSON.stringify({ kind: "protocol", message: "out of order" });
            }
            confirmed.push(token);
          },
          async close() {},
        };
      },
    },
  };
  const controller = new AbortController();
  const adapter = createNorthDomainAdapter(async () => fakeModule);
  const client = await adapter.connect({
    httpBaseUrl: "http://127.0.0.1:8080",
    wsUrl: "ws://127.0.0.1:8080/raep/v3/ws",
    signal: controller.signal,
  });
  assert.equal(seenSignal, controller.signal);

  const firstRead = client.nextDelivery();
  await assert.rejects(
    () => client.nextDelivery(),
    (err: unknown) => err instanceof NorthWasmError && err.kind === "protocol",
  );
  releaseFirst?.();
  const d1 = await firstRead;
  const d2 = await client.nextDelivery();
  assert.deepEqual(confirmed, []);
  await assert.rejects(
    () => client.confirmProcessed(d2!.ackToken!),
    (err: unknown) => err instanceof NorthWasmError && err.kind === "protocol",
  );
  await client.confirmProcessed(d1!.ackToken!);
  await client.confirmProcessed(d2!.ackToken!);
  assert.deepEqual(confirmed, ["1", "2"]);
});

test("nextEvent rejects sequenced deliveries instead of discarding ackToken", async () => {
  let calls = 0;
  const fakeModule: NorthWasmModule = {
    async default() {},
    NorthWasmClient: {
      async connect() {
        return {
          domain_name: "north.domain",
          domain_version: "2",
          async send_request() {
            return "req-1";
          },
          async next_frame() {
            calls += 1;
            if (calls === 1) {
              return { frame_json: '{"unseq":true}', ack_token: undefined };
            }
            return { frame_json: '{"seq":1}', ack_token: "1" };
          },
          async confirm_processed() {},
          async close() {},
        };
      },
    },
  };
  const adapter = createNorthDomainAdapter(async () => fakeModule);
  const client = await adapter.connect({
    httpBaseUrl: "http://127.0.0.1:8080",
    wsUrl: "ws://127.0.0.1:8080/raep/v3/ws",
  });
  assert.deepEqual(await client.nextEvent(), { unseq: true });
  await assert.rejects(
    () => client.nextEvent(),
    (err: unknown) => err instanceof NorthWasmError && err.kind === "protocol",
  );
  await client.close();
});

test("pre-aborted AbortSignal rejects before opening WebSocket", async () => {
  let loaded = false;
  const adapter = createNorthDomainAdapter(async () => {
    loaded = true;
    throw new Error("must not load");
  });
  const controller = new AbortController();
  controller.abort();
  await assert.rejects(
    () =>
      adapter.connect({
        httpBaseUrl: "http://127.0.0.1:8080",
        wsUrl: "ws://127.0.0.1:8080/raep/v3/ws",
        signal: controller.signal,
      }),
    (err: unknown) => err instanceof NorthWasmError && err.kind === "interrupted",
  );
  assert.equal(loaded, false);
});
