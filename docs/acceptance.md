# Acceptance ledger

Tie each result to an exact commit, a reproducible command, the platform, version and backend, the outcome, and its limitations. Design approval, pending CI, an isolated library test, and the absence of a failure do not close a gate. States: defined, reviewed, implemented, verified, blocked, not applicable. Phase 0 defined W01–W23 only. Record dependency probes separately; they do not establish North's results.

| ID | Gate and discriminating test | Evidence required for closure |
|---|---|---|
| W01 | Scope and ownership: no historical products, alternate clients, or plugins in the workspace or interfaces. | Inventory and review APIs and executables; confirm fixtures are not installed. |
| W02 | Research, comparisons, and decisions precede code; traceability includes dates and sources. | Independent review of the exact contract SHA and every source section; explain open items and map them to phases. |
| W03 | Explicit vocabulary, scopes, and IDs; two resources with the same suffix but different scopes do not share state. | Rustdoc, compile-fail coverage for distinct types, and scoped storage tests. |
| W04 | Validate IDs, states, errors, and limits. Do not flatten failures or report them as successful terminal states. | Compile-fail tests for mixed IDs, invalid constructors, admission reuse, and arithmetic and error suites. |
| W05 | Embeddable runtime, dependency graph, one owner, and no forbidden dependencies. | `cargo metadata --locked`, features and targets, and standalone embedding; mutation tests for dependency aliases, sources, build/dev/target edges, and duplicates. |
| W06 | Norte SDK from crates.io, explicit configuration, binding, streaming and limits, errors and partial results, and continuity. | Exact lockfile; binary test with a deterministic provider and live route only when authorized; truncation and events after Finish; a different binding cannot read continuity. |
| W07 | Real ICR: verifiable facts change binding or validation; explicit offline behavior, provenance, and knowledge states. | Real resolver at a pinned revision; tests for Known, Unknown, Disputed, and Ambiguous, including dates and conditions. The host can still deny supported actions. No Git-sourced Norte in the final graph. |
| W08 | RAEP is the only protocol boundary. No custom parser, retry mechanism, or client. | Official peer; test only advertised carriers, authentication, incompatible peers, and actual principal/scope/session binding rather than raw ID equality. |
| W09 | Memory and durable adapters run the same supervisor, lifecycle, and authorization using one semantic store contract. Atomic admission, CAS, settlement, and bounded recovery where supported. | Run the same inference and admission conformance through Memory and SQLite with no alternate production path. Prove a deterministic single winner, unchanged state on rejection, fault handling at write boundaries, exact reopen for durable storage only, and no durable capability on Memory. Audit external JSONL feasibility without adding a backend dependency to the runtime. |
| W10 | Authority and fencing: revocable grants, leases, protected interactions, and admission semantics. | Deterministic races covering same-owner takeover, detach, expiry, epoch changes, fence loss, and duplicates; reject replies without evidence and never duplicate previously admitted work. |
| W11 | Lifecycle, cancellation, supervision, and shutdown. Never retry an indeterminate external effect. | Cancel versus terminal and shutdown versus admission races; durable failure before and after intent and outcome; classify any activity left at shutdown. |
| W12 | Heterogeneous inputs and outputs, a third operation without core or CLI edits, authorized capabilities, and no parallel engine for operations or views. | Static typed fixtures; public discovery and invocation; revoked read, bounded write, correlated interaction, and schema derived from the effective type. |
| W13 | Canonical recovery, replay, a fresh client, explicit gaps, and no resubmission. | Separate processes and independent CLI state; abrupt restarts at distinct boundaries; ACK ≤6 after receiving 8 positions but applying only 6; retained and gap cases; extend the frozen test rather than reusing the same cursor. |
| W14 | Bounded observability and accounting without PII or snapshot accumulation. | Final and partial usage fixtures, absence distinct from zero, identity per attempt, and no secrets in logs or Debug output. |
| W15 | Working daemon and CLI, safe local administration after restart; an HTTP 200 or PID does not establish service identity. | Real binaries, empty profile, authenticated readiness, rejection of a wrong or remote service and reused PID, and correct stdout and exit behavior. |
| W16 | Full integration: build, streaming, ICR, operations, security, recovery, shutdown, and installation. | Complete matrix and independent review at the exact SHA; a dynamic runner does not replace the composition root. |
| W17 | Reproducible performance measurements: separate authentication, admission, storage, projection, and delivery from provider latency. | Cold and warm runs; p50/p95/p99, rates, bytes, memory, and active work under saturation; record fixtures, platform, and limits. Do not present a microbenchmark as an end-to-end improvement. |
| W18 | Public documentation and verifiable examples; configuration, schemas, and help derived from contracts. | Executed Rustdoc examples, clean regeneration, valid links, and a clear distinction between requirements and implementation. |
| W19 | Git, identity, and merge hygiene: complete messages and unmodified human identity. | Verify author and committer, staged message, and all commits; exact-SHA review and CI, merge and post-merge CI, and safe cleanup within North only. |
| W20 | Single verification and CI entry point; Cargo lints, versions, lockfile, licenses, sources, and distribution. | Formatting, Clippy, tests, docs, no-default-features, MSRV, cargo-deny, cargo-machete, clean installation, and graph checks; exact-SHA CI and negative fixtures. |
| W21 | Generic-first without North-owned dynamic JSON or round-trips for known types. | Positive: consumer without Serde and a third operation without core or CLI changes. Compile-fail for incompatible IDs or input types; lints catch macros, aliases, and inferred JSON. Invalid DTOs or oversize payloads fail before effects. Rustdoc and review of the exact adapter allowlists. |
| W22 | Async ownership and effective limits. | Tests for bytes, items, traversal, time, concurrency, backpressure, and scope isolation; task joins and monotonic deadlines. |
| W23 | Rust source quality: no silencing, abandonment, test-driven API widening, or unchecked files. | Inherited lints; checker negatives for missing inheritance, renames, and expired exemptions; pedantic Clippy, audit, and reviewed metrics. |

## First-slice evidence, not final acceptance

The phase 1 review covers less than the candidate. The integration PR records the exact revision and CI.

| Partial gates | Observed scenario | Reproduction |
|---|---|---|
| W04, W05, W20 | Rust 1.89.0 and stable on Linux; resolved metadata enforces dependency boundaries, a single crates.io Norte source, Rustdoc, and strict Clippy. | `sh scripts/verify.sh` in a clean checkout. |
| W06, W07, W08, W15 | With real processes in explicit mode and known ICR mode, a prompt crosses RAEP WebSocket and the SDK, emits UTF-8 before the terminal outcome, and is not resubmitted. Invalid bearer and mismatched ICR binding are rejected. | `python3 tests/first_inference.py` and `python3 tests/first_inference.py --icr`; deterministic local SSE provider, not live. |
| W09, W11, W14 | Same storage contract with a fixture and SQLite: CAS, failure before effect, receipts under saturation, bounded orphan handling and observations, startup and shutdown, and late or partial usage. | `cargo test --workspace --locked`. Reopening actual store rows does not establish RAEP journal survival across processes. |
| W13 | The official client receives 8 positions, applies 6, and sends ACK 6; the gap makes loss explicit and reconnection requests position 6 without resubmission. | `cargo test --locked -p north-cli --test ack_boundary`; typed test carrier, not post-restart bootstrap. |

**W05 / W11 implementation gap:** The concrete supervisor is still implemented in the daemon crate and depends on its SQLite store and provider composition. A storage trait and a standalone core build do not demonstrate an embeddable supervised runtime. W05 therefore remains open, and daemon evidence for W11 does not establish independent embedding.

## Retained replay and a gap (W13, partial)

The producer and a fresh observer with no prior cursor apply the same seven events within the retention window. After the observer acknowledges them, another process receives a correlated gap and no data. An invalid credential cannot access replay. The local provider receives only the original request. After building on Linux, run `python3 tests/first_inference.py --status-peer --recovery-peer`. See [Decision 0003](decision-0003-live-retention.md) for commands, scope, and limitations. This does not close W13.

## CLI discovery (W12, partial)

`python3 tests/discovery_foreground.py` runs both binaries on Linux. An invalid credential is rejected without stdout. The diagnostic credential sees the public agent but no operation contracts; the owner receives the authorized v1 status descriptor, which is read-only and scoped to executions. No session is created and no provider connection opens. The CLI prints a bounded document from official RAEP types; negotiated capabilities are the intersection for that connection. This does not verify generic invocation, live revocation, or protected interactions.

## Retained reads through the CLI (W13, partial)

`python3 tests/first_inference.py --status-peer --recovery-peer` checks that two independent `north observe` invocations read the same visible prefix from the origin without taking control or reclaiming events. The fixture rejects invalid credentials, a nonexistent session, and reading from the origin after another client authorizes reclamation. Observation adds no provider POST. The output is a projection of text and states, not every event or recovery across daemon starts.

## Host restart and modeled exclusion (W13, partial)

On Linux, two process exits bypass graceful shutdown. The real supervisor reopens SQLite: work admitted without Start becomes Cancelled; work that had started, was being cancelled, or emitted partial text becomes Indeterminate. Receipts, IDs, UTF-8 text, and canonical observations survive. Only new work yields a local SSE request; none of the retries opens a new provider connection. Run `cargo test --locked -p north-daemon --bin northd process_lease_and_crash_recovery`.

`cargo test --locked -p north-daemon --test recovery_bridge` checks atomic ordering of sealing and admission, advancement of the fence, rejection of tickets from another owner, scope, or session even with colliding identities, and marker rollback when receipt insertion fails. These transactions belong to the disposable SQLite **fixture**, not a RAEP journal or a production migration. See the [proposed design](decision-0006-durable-recovery-draft.md). The supervisor test uses domain keys, not a RAEP client recovering after restart.

## Isolated RAEP conformance and restart (W13, partial)

`cargo test --locked -p north-daemon --bin northd store::journal_fixture::port` runs the pinned RAEP storage conformance suite and process tests. In the completed-stream case, the real host and SDK leave seven events and their checkpoint before abrupt exit. The new process receives only the session ID and first rejects takeover of the live lease. After advancing the test clock to the exact expiry, the process retains the stream and reproduces all seven typed envelopes under a higher token. It rejects the old token. No call reaches the execution port in the second process, and the local SSE provider receives one request in total.

That completed-stream case exercises the RAEP dispatcher with two disposable databases, not the WebSocket carrier or CLI after restart. It does not establish atomic admission across the journal and the host or recovery during inference. Production does not advertise DurableRecovery.

## Crash between reservation and admission (W13, partial)

On Linux, `cargo test --locked -p north-daemon --bin northd pre_admit::` runs two processes against the disposable NRBF/1 format. The first exits with a RAEP Submit reservation and durable marker, before calling the host and without an execution row. After controlled lease expiry, a fresh observer triggers reconciliation through the official dispatcher. The host proves that Submit never started and rejects it. Repeating its key creates no work; a distinct invocation with the same message results in one request to the SSE fixture and the only execution row. The parent observes no provider request before the new invocation.

The test shares one SQLite connection between the journal and the private test host. It does not verify restart during inference, WebSocket reconnection after the crash, durable close, real-clock lease behavior, migration, or production DurableRecovery.

## Crash during inference (W13, partial)

`cargo test --locked -p north-daemon --bin northd in_flight::` uses the same fixture format and two Linux processes. The SSE fixture emits only `café ` and leaves the socket open. The first process confirms that acceptance, the four-event prefix, and its cursor have been stored, then exits abruptly. A fresh observer retrieves exactly those four events and receives the message closure and an indeterminate outcome for the same execution without duplicating text. Reopen does not call the Submit port again; the same request preserves the execution ID and the provider receives one request in total.

A separate transaction test exercises the earlier crash window between host commit and RAEP Accepted. It is not another process-restart test. These results do not establish reconnection through the real transport or enable production recovery.

## Local service check (W15, partial)

On Linux, the real CLI verifies the expected launch via RAEP with a discovery-only credential. It distinguishes another launch, a stale locator, and an unresponsive listener. Restart does not repeat inference. After building, run `python3 tests/local_service.py`. See [Decision 0004](decision-0004-local-service.md) for scope and limitations. This does not establish distribution or correct behavior when the locator is replaced during successful discovery.

## Installation and measurement (partial)

- W20: Both binaries were installed temporarily from a Git tree, using a Linux test build with locked, cached dependencies. Explicit and ICR selection and local status were exercised. This does not cover an empty cache, distribution, or license clearance for publication.
- W17: 100/100 warm samples each at simulated waits of 0 and 50 ms, with 5 cold samples and 5 additional warmup runs per series. This verifies the procedure in Debug; it does not set a Release performance threshold or estimate provider costs.
- W17: With two concurrent requests held, the third is rejected without a provider request or an execution row. Both originals finish and the same daemon accepts fresh work. The rejection is still `BackendFailure`; the test does not establish fairness, concurrent throughput, or a capacity-specific error contract.

See [Verification](verification.md) for commands, conditions, and limitations.

Unverified: live provider I/O, distribution on other platforms, complete public heterogeneous operations, live revocation, protected interaction fencing, durable RAEP recovery, bootstrap after a retention gap, and service lifecycle administration beyond the foreground CLI on Linux. W10, W12, W13, W16, and the remaining candidate gates are open.
