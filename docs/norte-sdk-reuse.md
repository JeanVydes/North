# Norte SDK reuse audit

**Baseline:** North portable supervisor `7a8326c`, integrated at
`1f9aa94`; historical North checkpoint `ad068e5`. SDK source:
[crates.io release 0.1.0, commit 5303862](https://github.com/JeanVydes/Norte/tree/5303862eed36aa4bc142e9e96d5c0244d1ddc1fb).
This table records the original source audit; [current SDK source policy](references.md#current-norte-sdk-source) supersedes the original registry requirement. Registry package VCS metadata associates the inspected packages with that
exact commit. This is an inventory and ownership decision, not permission
to add dependencies. The [supervision audit](decision-0008-supervision-boundary.md)
governs where the integration belongs.

| Area | Classification | Decision |
| --- | --- | --- |
| [Model, request, and stream](https://github.com/JeanVydes/Norte/tree/5303862/norte-core/src/model) | Reused | Depend on `norte-core` without default features under the current SDK source policy. Keep the concrete wire in composition. Use the upstream request, stream, events, and limits directly. |
| [Stream accumulator and accumulated result](https://github.com/JeanVydes/Norte/blob/5303862/norte-core/src/stream/fold/assemble.rs) | Reused for live folding; partial materialization pending | In the pending materialization cut, replay committed native events and use `StreamAccumulator::recover()` for partial output with typed assembly issues. No alternate parser. Recovery does not authorize sending another request, running tools, or claiming settlement. |
| [Messages, parts, origins, status, finish, and usage](https://github.com/JeanVydes/Norte/tree/5303862/norte-core/src/domain) | Reused in the native path; complete projection pending | Preserve SDK semantics. Inference finish and North execution outcome are distinct. The wire text view is a projection, not the internal model. Persist committed usage; do not reconstruct it from metrics. |
| [Continuity adapter, tokens, fragments, and replay decisions](https://github.com/JeanVydes/Norte/blob/5303862/norte-core/src/domain/continuity.rs) | Reused for accumulation; persisted binding-aware reconstruction pending | The adapter interprets its opaque state. Check the original effective binding and authority, and do not turn a valid replay decision into permission to dispatch. |
| [Layers, stack, continuations, and synthetic streams](https://github.com/JeanVydes/Norte/blob/5303862/norte-core/src/layer.rs) | Deferred; scoped upstream gap | `LayerContext` requires a session ID and turn; `Continuation::call(&self)` is reusable, not consumable admission. Do not fabricate a conversation or allow a layer to multiply authorized effects. Use SDK layers when these constraints can be resolved; do not write parallel middleware. |
| [Norte OTel](https://github.com/JeanVydes/Norte/tree/5303862/norte-otel/src) | Pending justified | At composition, use SDK telemetry, configuration, layers, transport, and instrumented streams for provider/SDK metrics. North owns admission wait, saturation, lifecycle, persistence, and durable accounting. RAEP owns delivery and reconnection. No duplicated provider timing or metrics-derived ledger. |
| [Capabilities](https://github.com/JeanVydes/Norte/tree/5303862/norte-core/src/capability), [binding, profile, and transport](https://github.com/JeanVydes/Norte/tree/5303862/norte-http/src) | Partially reused | Reuse generation/operation capability vocabulary, vendor/service/model binding, quirks, authentication, and transport policy. ICR evidence is not a grant. The current text/chat configuration does not generalize to other wires or arbitrary quirks; do not create parallel North profiles. |
| [Typed SDK errors](https://github.com/JeanVydes/Norte/blob/5303862/norte-core/src/error.rs) and [transport classifiers](https://github.com/JeanVydes/Norte/blob/5303862/norte-http/src/client/failure.rs) | Partially reused | Keep the sanitized, correlated execution diagnosis separate from the original error and its `provider_kind` / `retry_after`. Treat `never_reached_provider` as evidence only where trusted HTTP connect-stage provenance establishes it. `is_transient` is not retry authority. |
| [Nominal IDs and digest](https://github.com/JeanVydes/Norte/blob/5303862/norte-core/src/id/mod.rs) | Partially reused; digest candidate | Model/provider IDs and wire family are useful; `ModelRef` is not a service or endpoint binding. Reuse `Digest` for byte identity if suitable, with distinct nominal types for binding and request commitments. It does not provide canonical request semantics. `GenerationId` is not `ExecutionId`; SDK correlation is not a RAEP session. |
| [Norte testing](https://github.com/JeanVydes/Norte/tree/5303862/norte-testing/src) | Pending justified, dev-only when used | Reuse scripted, failing, and probe models, strict/opaque continuity, and trait conformance. Retain North-specific assertions for committed admission at first poll, CAS, drain, and recovery. SDK conformance does not prove those invariants. |
| [Typed tool arguments, declarations, and execution](https://github.com/JeanVydes/Norte/tree/5303862/norte-core/src/tool) | Outside this slice; reuse on need | Use `ToolArgs`, `FnExecutor`, SDK declarations and schema derivation, and the SDK macro where they fit. Erased registry invocation accepts `serde_json::Value`, and tool context has dynamic metadata. Keep that representation confined upstream; it is not a North contract. A typed-only erased invocation is an upstream question only if required. No second registry, tools, plugins, or agent policies in this campaign. |
| [Blob storage](https://github.com/JeanVydes/Norte/blob/5303862/norte-core/src/blob.rs), [media and preprocessing](https://github.com/JeanVydes/Norte/blob/5303862/norte-core/src/preprocess.rs), [provider files](https://github.com/JeanVydes/Norte/blob/5303862/norte-core/src/files/port.rs) | Outside this slice; reuse on need | Content-addressed bytes, media adapters, and provider file handles are distinct. Reuse existing ports; North supplies scoped access, budgets, retention, and durable ownership. A blob ID is not authority. |
| [Other neutral inference contracts](https://github.com/JeanVydes/Norte/tree/5303862/norte-core/src) | Not applicable to this increment | Embeddings, rerank, decision, batch, realtime, moderation, and token counting do not require speculative North adapters. Adopt the appropriate SDK contract only at its first real use. |

## Independent provider-observation checkpoint

North `c648b7b` still builds an uninstrumented Norte HTTP transport at
the composition boundary. The installed `norte-otel 0.1.0` package
identifies SDK revision `5303862`; its
[`OtelTransport`](https://github.com/JeanVydes/Norte/blob/5303862/norte-otel/src/transport/mod.rs)
decorates that existing port without requiring a session, a layer, a
collector, or a change to the supervisor. Test that candidate first
with an in-process recorder and propagation disabled. Do not install
a global provider or export telemetry by default. The successful single-send
fixture should record one HTTP attempt with retries disabled and no extra send
on rejection or replay. HTTP attempts are not model invocations, and admission
need not send at all. Use synthetic sentinel credentials, content, continuity
and provider request IDs to verify redaction. Transport spans include request
IDs independently of propagation; filter spans before export or use metrics only.

Keep the layers milestone separate: the published `LayerContext` requires
a session and turn, and the continuation is callable more than once.
Neither a synthetic session nor an SDK layer grants another provider
call. Likewise, replaying native events into the SDK accumulator is a
read-only operation; do not infer durable continuity compatibility or
dispatch authority from an assembled snapshot.

Use the existing deterministic SSE provider for paired baseline and
instrumented runs on the same build, recording compiler, platform,
sample count and admission-to-first-provider-poll separately from
provider delay, North store/settlement and RAEP delivery. HTTP first-body
time is not first-token time, and HTTP success does not establish settlement. In-process or provider-free microbenchmarks cannot certify live-provider latency.
Record durable usage from committed native events, never from an
exporter or timing metric. No performance or instrumentation result is
claimed here.

Independent upstream-only check: the published package passed all 22 tests
from `transport`, `privacy`, and `http_measurement` on Linux, Rust 1.100.1,
with `cargo test --offline --locked --test transport --test privacy --test
http_measurement`. Its in-memory fixtures observed one scripted send,
no default propagation, and no content sentinels, but did record raw
request and response IDs. This does not verify a North filter,
North integration, an exporter or any latency claim.

## Supervisor corrections, in scoped increments

- **Request identity:** bind invocation, scope, exact trusted service binding,
  effective typed request, and commitment at admission. Today the public
  caller supplies the commitment separately. Require conflict on an
  effective change and exact replay on an unchanged submission. Do not
  use Debug output, credentials, a bare `ModelRef`, or a new general
  hashing protocol as the identity.
- **Budgets and progress:** the SDK defaults include 8 MiB per accumulated
  part and 32 MiB total, 4,096 parts, and 1 MiB continuity. SQLite bounds
  an encoded record at 96 KiB, not an accumulated part. Measure effective
  request bytes, counts, largest encoded event, opaque metadata, usage,
  observations and durable growth separately. Enforce composition
  budgets before admission where knowable, and check the actual bounded
  encoding before commit. After a possible external effect, overflow is
  not permission to resend. Bound observer fanout and blocking store work
  separately from inference admission; reserve settlement progress.
- **Diagnostics and ownership:** a first error at drain is not a durable
  per-execution diagnosis. Store a bounded redacted classification with
  `ExecutionId` and keep original causes only at the trusted boundary.
  Prove exclusion for competing starts over the same scope, including
  abandoned awaiters and drain; do not add a supervisor or router per binding.
- **Conformance:** run an identical scripted request, events, counters,
  and before/after-start failures through Memory and SQLite. Retain the
  real binary test with Norte SSE and ICR. JSONL is not required.

## Historical equivalence ledger

The historical PR #1 is evidence, not an integration branch. Port only
isolated guarantees through the reviewed portable architecture. Keep the
branch until exclusive useful work has been accounted for.

| Historical item | Integrated equivalent | Remaining evidence |
| --- | --- | --- |
| Durable first execution through official RAEP | PR #2 native events and usage, real daemon and CLI, portable supervisor | Retest on final main for each change. |
| Discovery and read-only status | Not established by this merge | Authorized descriptors and status through the production CLI and host; deny wrong scope and unauthorized contracts. |
| Local service administration | Not established by this merge | Reintroduce only production-ready commands and prove lifecycle control. |
| Protected interaction fencing | Open | Competing and stale controller proofs with the production composition; no test-only authority path. |
| Retention and recovery | Store-level settlement evidence only | Authorized durable RAEP recovery, retention and boundary cases on the real composition, without repeating provider I/O or using the experimental supervisor. |

Do not modify or publish Norte SDK, RAEP, or ICR to close a gap without
authorization. Record upstream gaps with an exact source and a capability
that actually needs the change.
