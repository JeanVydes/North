# Decision 0007: one embeddable, SDK-native generation supervisor

**Scope:** generation admission and execution. This decision does not enable
durable RAEP recovery, generic remote invocation, or protected responses.

## Ownership

The public runtime owns one bounded supervisor, admission before dispatch,
revision-checked Start, observation, settlement, and shutdown. Both embedded
and daemon hosts call it through the same API. Its store is a generic
`Store`: no database, storage codec, or transaction language appears in the
runtime contract. The host authenticates the caller and supplies the authorized
scope and fingerprint of the effective request and binding. The supervisor
checks owner and exact configured model identity before admission or replay.
Matching a model reference alone is not an authorization grant.

Generation uses the registry-sourced `norte-core` 0.1.0 `Model`,
`ModelRequest`, and `StreamEvent`. The daemon constructs the configured
binding with the official wire and resolves ICR where configured. The
runtime neither creates that binding nor implements a second model port.
Tokio is scoped to supervision, not identity, revisions, lifecycle, or
the store contract. Native SDK types can carry upstream opaque fields;
North must not create or inspect a dynamic JSON model for those payloads.

## Evidence and outcomes

The runtime commits admitted intent before calling the model. An open
stream must produce exactly one SDK `Finish` event and drain successfully
before the generation is considered complete. Native usage is a snapshot,
not a delta; the most recent committed full snapshot, including known
cache and reasoning counters, survives interruption. An EOF without Finish,
invalid event order, timeout, or interruption while the SDK opens or drains
the stream cannot prove success or that no request was sent. Keep the typed
cause available to the worker owner and do not resend. The finish reason remains native observation data: tool
calls, refusal, truncation, and content filtering are not automatically
host failures and do not trigger additional work.

The store commits native observations and their cursor and usage updates
with the same CAS as the lifecycle. SQLite is one adapter that encodes
bounded, typed SDK records without inspecting unknown payloads. The new
schema rejects the prior schema rather than assigning fabricated native
results to old rows or modifying old databases. Memory has the same
domain behavior and no reopen promise. See [W09](acceptance.md) for the
external backend and portability checks.

The RAEP text projection uses only visible text and execution lifecycle. It
can skip committed native events while advancing its private host cursor.
It must not expose private provider evidence or synthesize delivery positions
or ACKs. Other native outputs remain in the scoped canonical observations;
adding an authorized projection is separate from defining execution.

## Acceptance

Exercise the same supervisor with injected Memory and a deterministic SDK
Model, and SQLite and the real Norte SDK path over a controlled provider.
Verify duplicate and saturated admission, scoped denials, rejection before
I/O, one attempt, typed observation order, partial usage on recovery, a
nontext finish without an extra effect, and bounded shutdown. The CLI
continues to exercise the standard RAEP WebSocket path. Record unsupported
surfaces and fixture-only coverage in the acceptance ledger.
