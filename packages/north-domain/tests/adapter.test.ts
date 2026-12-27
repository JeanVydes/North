import assert from "node:assert/strict";
import test from "node:test";
import {
  NORTH_DOMAIN_IDENTITY,
  NorthWasmError,
  createNorthDomainAdapter,
  parseWasmError,
} from "../src/index.ts";
import type { NorthReceivedFrameBinding, NorthWasmModule } from "../src/index.ts";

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
  const frames: NorthReceivedFrameBinding[] = [
    {
      kind: "deliver",
      frame_json: '{"seq":1}',
      ack_token: "1",
      resume_from: undefined,
      next_sequence: undefined,
    },
    {
      kind: "deliver",
      frame_json: '{"seq":2}',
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

test("nextEvent rejects sequenced deliveries while retaining them for nextDelivery", async () => {
  const frames: NorthReceivedFrameBinding[] = [
    {
      kind: "unsequenced",
      frame_json: '{"unseq":true}',
      ack_token: undefined,
      resume_from: undefined,
      next_sequence: undefined,
    },
    {
      kind: "deliver",
      frame_json: '{"seq":1}',
      ack_token: "1",
      resume_from: undefined,
      next_sequence: undefined,
    },
    {
      kind: "deliver",
      frame_json: '{"seq":2}',
      ack_token: "2",
      resume_from: undefined,
      next_sequence: undefined,
    },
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
  // Repeated nextEvent() still retains frame 1 without pulling frame 2.
  await assert.rejects(
    () => client.nextEvent(),
    (err: unknown) => err instanceof NorthWasmError && err.kind === "protocol",
  );
  assert.equal(rawReads, 2);

  const recovered = await client.nextDelivery();
  assert.deepEqual(recovered, { event: { seq: 1 }, ackToken: "1" });
  await client.confirmProcessed(recovered!.ackToken!);
  const second = await client.nextDelivery();
  assert.deepEqual(second, { event: { seq: 2 }, ackToken: "2" });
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
    {
      kind: "gap",
      frame_json: undefined,
      ack_token: undefined,
      resume_from: "4",
      next_sequence: "9",
    },
    {
      kind: "replay_expired",
      frame_json: undefined,
      ack_token: undefined,
      resume_from: "2",
      next_sequence: undefined,
    },
    {
      kind: "interrupted",
      frame_json: undefined,
      ack_token: undefined,
      resume_from: undefined,
      next_sequence: undefined,
    },
    {
      kind: "gap",
      frame_json: undefined,
      ack_token: undefined,
      resume_from: "4",
      next_sequence: "9",
    },
    {
      kind: "replay_expired",
      frame_json: undefined,
      ack_token: undefined,
      resume_from: "2",
      next_sequence: undefined,
    },
    {
      kind: "interrupted",
      frame_json: undefined,
      ack_token: undefined,
      resume_from: undefined,
      next_sequence: undefined,
    },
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
  const adapter = createNorthDomainAdapter(async () => fakeModule);
  const client = await adapter.connect({
    httpBaseUrl: "http://127.0.0.1:8080",
    wsUrl: "ws://127.0.0.1:8080/raep/v3/ws",
  });
  await assert.rejects(
    () => client.nextDelivery(),
    (err: unknown) => err instanceof NorthWasmError && err.kind === "backpressure",
  );
  assert.deepEqual(await client.nextClassified(), {
    kind: "gap",
    resumeFrom: "4",
    nextSequence: "9",
  });
  assert.deepEqual(await client.nextClassified(), {
    kind: "replay_expired",
    resumeFrom: "2",
  });
  assert.deepEqual(await client.nextClassified(), { kind: "interrupted" });
  await assert.rejects(
    () => client.nextDelivery(),
    (err: unknown) => err instanceof NorthWasmError && err.kind === "gap",
  );
  await assert.rejects(
    () => client.nextDelivery(),
    (err: unknown) => err instanceof NorthWasmError && err.kind === "replay_expired",
  );
  await assert.rejects(
    () => client.nextDelivery(),
    (err: unknown) => err instanceof NorthWasmError && err.kind === "interrupted",
  );
  await client.close();
});
