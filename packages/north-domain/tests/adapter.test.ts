import assert from "node:assert/strict";
import test from "node:test";
import {
  NORTH_DOMAIN_IDENTITY,
  NorthWasmError,
  createNorthDomainAdapter,
  isNorthFrame,
  parseWasmError,
} from "../src/index.ts";
import type { NorthReceivedFrameBinding, NorthWasmModule } from "../src/index.ts";

function frameJson(type: string, payload: Record<string, unknown> = {}, id = "f1"): string {
  return JSON.stringify({
    header: { version: "3.0", id, timestamp: 0, metadata: null },
    message: { type, payload },
  });
}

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

test("isNorthFrame rejects malformed wire payloads", () => {
  assert.equal(isNorthFrame(JSON.parse(frameJson("event.withheld"))), true);
  assert.equal(isNorthFrame(null), false);
  assert.equal(isNorthFrame({ header: { version: "2.0", id: "f" }, message: { type: "x" } }), false);
  assert.equal(isNorthFrame({ header: { version: "3.0", id: "f" }, message: {} }), false);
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
    () => client.sendRequest({ type: "request.discover", payload: {} }),
    (err: unknown) => err instanceof NorthWasmError && err.kind === "protocol",
  );
  assert.equal(await client.nextEvent(), null);
  await client[Symbol.asyncDispose]();
  assert.equal(closed, 1);
});

test("wsHeaders are forwarded through connect_with_headers", async () => {
  let capturedHeaders: string | undefined;
  const fakeModule: NorthWasmModule = {
    async default() {},
    NorthWasmClient: {
      async connect() {
        throw new Error("expected connect_with_headers");
      },
      async connect_with_headers(_url, _max, _timeout, headersJson) {
        capturedHeaders = headersJson;
        return {
          domain_name: "north.domain",
          domain_version: "2",
          async send_request() {
            return "req-1";
          },
          async next_frame() {
            return undefined;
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
    wsHeaders: { cookie: "raep_session=abc", origin: "http://127.0.0.1:8080" },
  });
  assert.deepEqual(JSON.parse(capturedHeaders ?? "{}"), {
    cookie: "raep_session=abc",
    origin: "http://127.0.0.1:8080",
  });
  await client.close();
});

test("explicit post-application confirmation rejects out-of-order, duplicate, and invalid tokens", async () => {
  const frames: NorthReceivedFrameBinding[] = [
    {
      kind: "deliver",
      frame_json: frameJson("event.withheld", {}, "f1"),
      ack_token: "1",
      resume_from: undefined,
      next_sequence: undefined,
    },
    {
      kind: "deliver",
      frame_json: frameJson("event.withheld", {}, "f2"),
      ack_token: "2",
      resume_from: undefined,
      next_sequence: undefined,
    },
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
              throw JSON.stringify({ kind: "protocol", message: "invalid or out of order token" });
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
  await assert.rejects(
    () => client.confirmProcessed("bogus"),
    (err: unknown) => err instanceof NorthWasmError && err.kind === "protocol",
  );
  // Application failure before confirmation leaves the cursor unadvanced.
  assert.throws(() => {
    throw new Error("simulated app failure before ack");
  });
  assert.deepEqual(confirmed, []);
  await client.confirmProcessed(d1!.ackToken!);
  // Duplicate confirmation rejected.
  await assert.rejects(
    () => client.confirmProcessed(d1!.ackToken!),
    (err: unknown) => err instanceof NorthWasmError && err.kind === "protocol",
  );
  await client.confirmProcessed(d2!.ackToken!);
  assert.deepEqual(confirmed, ["1", "2"]);
});

test("malformed wire JSON is rejected before returning a delivery", async () => {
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
            return {
              kind: "deliver",
              frame_json: '{"bad":true}',
              ack_token: "1",
              resume_from: undefined,
              next_sequence: undefined,
            };
          },
          async confirm_processed() {
            throw new Error("must never confirm malformed frame");
          },
          async close() {},
        };
      },
    },
  };
  const client = await createNorthDomainAdapter(async () => fakeModule).connect({
    httpBaseUrl: "http://127.0.0.1:8080",
    wsUrl: "ws://127.0.0.1:8080/raep/v3/ws",
  });
  await assert.rejects(
    () => client.nextDelivery(),
    (err: unknown) => err instanceof NorthWasmError && err.kind === "protocol",
  );
  await client.close();
});

test("nextEvent rejects sequenced deliveries while retaining them for nextDelivery", async () => {
  const f0 = frameJson("response.detached", {}, "f0");
  const f1 = frameJson("event.withheld", {}, "f1");
  const f2 = frameJson("event.withheld", {}, "f2");
  const frames: NorthReceivedFrameBinding[] = [
    { kind: "unsequenced", frame_json: f0, ack_token: undefined, resume_from: undefined, next_sequence: undefined },
    { kind: "deliver", frame_json: f1, ack_token: "1", resume_from: undefined, next_sequence: undefined },
    { kind: "deliver", frame_json: f2, ack_token: "2", resume_from: undefined, next_sequence: undefined },
  ];
  const confirmed: string[] = [];
  let rawReads = 0;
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
            rawReads += 1;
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
  const client = await createNorthDomainAdapter(async () => fakeModule).connect({
    httpBaseUrl: "http://127.0.0.1:8080",
    wsUrl: "ws://127.0.0.1:8080/raep/v3/ws",
  });
  assert.deepEqual(await client.nextEvent(), JSON.parse(f0));
  await assert.rejects(
    () => client.nextEvent(),
    (err: unknown) => err instanceof NorthWasmError && err.kind === "protocol",
  );
  await assert.rejects(
    () => client.nextEvent(),
    (err: unknown) => err instanceof NorthWasmError && err.kind === "protocol",
  );
  assert.equal(rawReads, 2);

  const recovered = await client.nextDelivery();
  assert.deepEqual(recovered, { event: JSON.parse(f1), ackToken: "1" });
  await client.confirmProcessed(recovered!.ackToken!);
  const second = await client.nextDelivery();
  assert.deepEqual(second, { event: JSON.parse(f2), ackToken: "2" });
  await client.confirmProcessed(second!.ackToken!);
  assert.deepEqual(confirmed, ["1", "2"]);
  assert.equal(rawReads, 3);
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

test("recovery delivery classifications and backpressure errors stay distinct", async () => {
  const frames: NorthReceivedFrameBinding[] = [
    { kind: "gap", frame_json: undefined, ack_token: undefined, resume_from: "4", next_sequence: "9" },
    { kind: "replay_expired", frame_json: undefined, ack_token: undefined, resume_from: "2", next_sequence: undefined },
    { kind: "interrupted", frame_json: undefined, ack_token: undefined, resume_from: undefined, next_sequence: undefined },
    { kind: "gap", frame_json: undefined, ack_token: undefined, resume_from: "4", next_sequence: "9" },
    { kind: "replay_expired", frame_json: undefined, ack_token: undefined, resume_from: "2", next_sequence: undefined },
    { kind: "interrupted", frame_json: undefined, ack_token: undefined, resume_from: undefined, next_sequence: undefined },
  ];
  let throwBackpressure = true;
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
            if (throwBackpressure) {
              throwBackpressure = false;
              throw JSON.stringify({ kind: "backpressure", message: "window full" });
            }
            return frames.shift();
          },
          async confirm_processed() {},
          async close() {},
        };
      },
    },
  };
  const client = await createNorthDomainAdapter(async () => fakeModule).connect({
    httpBaseUrl: "http://127.0.0.1:8080",
    wsUrl: "ws://127.0.0.1:8080/raep/v3/ws",
  });
  await assert.rejects(
    () => client.nextDelivery(),
    (err: unknown) => err instanceof NorthWasmError && err.kind === "backpressure",
  );
  assert.deepEqual(await client.nextClassified(), { kind: "gap", resumeFrom: "4", nextSequence: "9" });
  assert.deepEqual(await client.nextClassified(), { kind: "replay_expired", resumeFrom: "2" });
  assert.deepEqual(await client.nextClassified(), { kind: "interrupted" });
  await assert.rejects(() => client.nextDelivery(), (err: unknown) => err instanceof NorthWasmError && err.kind === "gap");
  await assert.rejects(() => client.nextDelivery(), (err: unknown) => err instanceof NorthWasmError && err.kind === "replay_expired");
  await assert.rejects(() => client.nextDelivery(), (err: unknown) => err instanceof NorthWasmError && err.kind === "interrupted");
  await client.close();
});
