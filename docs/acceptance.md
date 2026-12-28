# Acceptance ledger

Tie each result to an exact commit, a reproducible command, the platform, version and backend, the outcome, and its limitations. Design approval, pending CI, an isolated library test, and the absence of a failure do not close a gate. States: defined, reviewed, implemented, verified, blocked, not applicable. Phase 0 defined W01–W23 only. Record dependency probes separately; they do not establish North's results.

| ID | Gate and discriminating test | Evidence required for closure |
|---|---|---|
| W01 | Scope and ownership: no historical products, alternate clients, or plugins in the workspace or interfaces. Native extensions compose only through the generated host of `docs/extensions.md`; no loader, ABI, dynamic library, WASM, IPC plugin or hot reload is permitted. | Inventory and review APIs and executables; confirm fixtures are not installed in the stock daemon and the generated host is an external artifact. |
| W02 | Research, comparisons, and decisions precede code; traceability includes dates and sources. | Independent review of the exact contract SHA and every source section; explain open items and map them to phases. |
| W03 | Explicit vocabulary, scopes, and IDs; two resources with the same suffix but different scopes do not share state. | Rustdoc, compile-fail coverage for distinct types, and scoped storage tests. |
| W04 | Validate IDs, states, errors, and limits. Do not flatten failures or report them as successful terminal states. | Compile-fail tests for mixed IDs, invalid constructors, admission reuse, and arithmetic and error suites. |
| W05 | Embeddable runtime, dependency graph, one owner, and no forbidden dependencies. | `cargo metadata --locked`, features and targets, and standalone embedding; mutation tests for dependency aliases, sources, build/dev/target edges, and duplicates. |
| W06 | Norte SDK from one exact canonical Git revision, explicit configuration, binding, streaming and limits, errors and partial results, and continuity. | Exact lockfile; binary test with a deterministic provider and live route only when authorized; truncation and events after Finish; a different binding cannot read continuity. |
| W07 | Real ICR: verifiable facts change binding or validation; explicit offline behavior, provenance, and knowledge states. | Real resolver at a pinned revision; tests for Known, Unknown, Disputed, and Ambiguous, including dates and conditions. The host can still deny supported actions. No second or alternate Norte SDK source in the final graph. |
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
| W19 | Git, identity, and merge hygiene: complete messages and unmodified human identity. | Verify author, committer, staged message and full range. Follow the [mandatory procedure](#w19-review-and-integration) within North only. |
| W20 | Single verification and CI entry point; Cargo lints, versions, lockfile, licenses, sources, and distribution. | Formatting, Clippy, tests, docs, no-default-features, MSRV, cargo-deny, cargo-machete, clean installation, and graph checks; exact-SHA CI and negative fixtures. |
| W21 | Generic-first without North-owned dynamic JSON or round-trips for known types. | Positive: consumer without Serde and a third operation without core or CLI changes. Compile-fail for incompatible IDs or input types; lints catch macros, aliases, and inferred JSON. Invalid DTOs or oversize payloads fail before effects. Rustdoc and review of the exact adapter allowlists. |
| W22 | Async ownership and effective limits. | Tests for bytes, items, traversal, time, concurrency, backpressure, and scope isolation; task joins and monotonic deadlines. |
| W23 | Rust source quality: no silencing, abandonment, test-driven API widening, or unchecked files. | Inherited lints; checker negatives for missing inheritance, renames, and expired exemptions; pedantic Clippy, audit, and reviewed metrics. |

## Storage correction acceptance

[Storage boundaries](storage-correction.md) extend W05, W09, W10, W11,
W13, W20 and W22. Verify the asynchronous contract on Memory and the
[three relational engines](relational-evidence.md) separately from
[Linux daemon acceptance](../crates/north-daemon/SEAORM-SQLITE.md).
The daemon must reject unsupported platforms, missing seals, incompatible
formats and obsolete selectors before readiness. Non-Linux daemon use is
unsupported, not a pending portability claim. No experimental data importer
is required. Existing data must remain untouched.

## First-slice evidence, not final acceptance

The phase 1 review covers less than the candidate. The integration PR records the exact revision and CI.

| Partial gates | Observed scenario | Reproduction |
|---|---|---|
| W04, W05, W20 | Linux workspace verification checks the declared compiler floor and stable. Resolved metadata enforces dependency boundaries and a single exact Norte Git source; the verifier also runs Rustdoc and strict Clippy. This check does not install the binaries. | `sh scripts/verify.sh` in a clean checkout. |
| W06, W07, W08, W15 | With real processes in explicit mode and known ICR mode, a prompt crosses RAEP WebSocket and the SDK, emits UTF-8 before the terminal outcome, and is not resubmitted. Invalid bearer and mismatched ICR binding are rejected. | `python3 tests/first_inference.py` and `python3 tests/first_inference.py --binding-selection`; deterministic local SSE provider, not live. |
| W09, W11, W14 | Shared storage and lifecycle checks: CAS, failure before effect, receipts under saturation, bounded orphan handling and observations, startup and shutdown, and late or partial usage. | `cargo test --workspace --locked`. Reopening actual store rows does not establish RAEP journal survival across processes. |
| W13 | The official client receives 8 positions, applies 6, and sends ACK 6; the gap makes loss explicit and reconnection requests position 6 without resubmission. | `cargo test --locked -p north-cli --test ack_boundary`; typed test carrier, not post-restart bootstrap. |
| W13 | After one processed event and one unconfirmed event, a new official WebSocket client resumes from the confirmed cursor on the original session and stream. After a clean disconnect, the retained decoded event envelope matches and the same execution settles; the SSE peer receives one request. | `python3 tests/first_inference.py --live-reconnect`; real daemon and SQLite, one live process, held local SSE peer. A third client requesting the ACK-reclaimed origin receives a scoped ReplayUnavailable response without attachment or resubmission. The daemon does not negotiate durable recovery. |

## Native generation supervision (partial W05, W06, W09, W11, W14)

`cargo test --locked -p north-runtime --test storage` drives the public
supervisor with Memory and a deterministic Norte SDK Model. It checks
multiple messages, an exact nontext-specific finish reason, trailing rich
usage, scope and binding denials, replay and saturation, and no dispatch
after failed Start or shutdown before Start. Missing, duplicate, or invalid
Finish sequences cannot turn into a successful execution. Memory makes
no restart promise.

`python3 tests/first_inference.py` drives the ICR-backed supervisor inside
the daemon with SQLite and the real Norte SDK against an SSE fixture.
`python3 tests/first_inference.py --binding-selection` exercises per-execution
binding selection through the real CLI and daemon using Memory; it does not
establish restart behavior.
`--usage-recovery` holds the stream open after Finish and a committed rich
usage report, kills the daemon, and reopens the same SQLite file. The native
report survives unchanged, the original execution is indeterminate, and
the fixture receives no second request. `--fault-then-ok` independently
checks that a truncated stream settles indeterminate, a subsequent request
finishes in the same daemon, and graceful shutdown still succeeds. These
are domain recovery and supervision checks, not reconnection through a
durable RAEP journal.

The sealed SQLite profile uses a 250 ms busy timeout. This is not a
retry of an admission or external effect, a storage-interface requirement,
or a bound on total shutdown time.

## Remaining boundaries

The live-session witness does not establish CLI resume,
replay after daemon restart, or recovery when the retained range has expired.
Protected controller responses, durable RAEP recovery, gap bootstrap,
and live-provider validation are not verified here.

## Open protocol and operation evidence

W12 and W21 remain open. At `c273f506`, reproduce the
[operation boundary decision](extension-boundary-research.md#experimental-operation-checkpoint)
on Linux with the [workspace prerequisites](../README.md):

```sh
cargo test --locked -p north-daemon --bin northd wire::operations::heterogeneous_reads_use_the_daemon_registry -- --exact
cargo build --locked -p north-daemon -p north-cli
python3 tests/first_inference.py
```

Require exactly one matching Rust test to pass. It runs three synthetic
reads over WebSocket with Memory and fixture grants. Malformed input and
revocation leave the handler count at three. The real CLI instead discovers
an empty operation list on the sealed SQLite daemon without opening a session
or calling the provider. Discovery is not generic CLI invocation. The
[#34 verification](https://github.com/JeanVydes/North/actions/runs/49429314975)
passed on `2a46d5b`; it is not a substitute for exact-revision CI and
independent review of a combined candidate.

North's current volatile RAEP journal, one-shot CLI and storage recovery
without another provider send do not establish a durable RAEP resume.
Test a new official client after disconnection using the same retained
execution, stream and confirmed cursor, including the exhausted-retention
response. With today's volatile journal, verify that restart does not
advertise durable resume. When a durable journal exists, separately verify
process-restart replay without resubmission.
Protected interaction responses remain closed. The RAEP candidate
controller admission primitive is not in North's pin and would order
only local admission against authority turnover; host authorization,
effect ownership and durable deduplication remain separate. Do not
change the pin or extend the wire to unblock this evidence.

## W19 review and integration

W19 requires substantive code review, verified acceptance criteria, dependency
graph validation and passing CI tied to the exact candidate SHA. External
technical review is permitted, but no particular model, reviewer handle,
number of reviewers, formal GitHub review record or multi-agent approval is
required. Record review findings and their resolution accurately; never invent
an approval. Jean authorizes integration of the current five-repository
cohort, in dependency order and using merge commits. This authorization does
not permit bypassing repository protections, required checks or merge queues,
rewriting history, pushing directly to main, or claiming unverified results.

### Required sequence

1. Investigate existing implementations under the [reuse policy](../AGENTS.md#reuse-existing-implementations).
   Audit main, relevant branches and PRs, shared contracts and real consumers.
2. Verify the implementation against its documented ownership, contracts,
   invariants and acceptance criteria. Review the code and complete
   composition, including dependent changes; isolated checks do not prove
   integration. Resolve concrete findings before merging.
3. Verify exact dependency revisions, the resolved dependency graph and
   repository-specific gates. Do not weaken checks or claim unsupported
   behavior.
4. Require passing CI for the exact final head and confirm the tested
   composition against the current base. A changed head or base invalidates
   that evidence and requires the affected checks to run again.
5. Before each authorized merge, recheck the exact head, base, CI, merge
   method and repository controls. Merge the cohort in dependency order with
   merge commits. Stop on drift or a protection/queue requirement; never
   bypass it.
6. Verify CI on each resulting main SHA and verify integrated guarantees
   through their consumers. Investigate regressions before closure.
7. Update the inventory with evidence and account for residual work. Clean up
   only authorized, verified artifacts. Preserve branches, worktrees and
   unique evidence unless preservation is proven and removal authorized.

### Cumulative audit and closure

Track previous findings, fixes, regressions, shared contracts, dependencies,
pending integrations, unverified guarantees, architecture decisions and debt.
Recheck existing findings rather than reporting them as new. Distinguish
defects, risks, proposals and insufficient evidence. Assign each finding one
of seven statuses, separate from the six gate states above: **resolved and
verified**, **partially resolved**, **pending**, **blocked**, **regression**,
**insufficient evidence**, or **not applicable with justification**.
Reports, documentation, a merge or passing CI alone never resolve a finding.

For each stable obligation ID record source, scope, status, causal dependencies,
responsible agent, implementation or decision, verifiable evidence, findings,
acceptance criteria, applicable exact SHA, independent reviews and outstanding
authorization. Add IDs without repurposing old ones. Prove equivalence for
duplicates, cite revocations, justify exclusions and demonstrate blockers.
Keep useful work moving during reviews, reporting and local blocks. Recover
interrupted work and distinguish assigned from running; do not manufacture
work. Close obligations only with the evidence and acceptance criteria recorded
for their exact scope and SHA.

Report functional parity (excluding the TUI), architecture maturity, code
quality, security, performance, integration and guarantee coverage separately.
Prerequisites are not delivered functionality. Any percentage requires a
verifiable inventory, denominator, weights, acceptance criteria and evidence.

## Block 5 verification addendum

Cross-repository Block 5 verification (excluding Publication, which requires
separate explicit authorization) is recorded in
[block5-verification.md](block5-verification.md) and
[benchmarks.md](benchmarks.md). That addendum covers the aligned five-repo
revision graph (`Norte 95bfe9b5`, `ICR 76ddc5d3`, `RAEP 431789e6` merged PR #23,
`North` PR #105, `NorthExtensions` PR #40), B3-01/B3-02/B3-03/B3-04/B3-05 and
B4-01/B4-02 remediations (including `recovery_matrix.rs` for recovery without
checkpoint, gap reporting, unconfirmed drop redelivery, and restart replay
without re-admission), security redaction and journal/HTTP/WS boundary
tests, reproducible release benchmarks and 1,500-cycle longitudinal soak
(`.github/workflows/soak.yml`), telemetry reuse of `norte-otel` without
duplicate layers, reproducible `SIGTERM` configuration profiles, Rust↔WASM
TS codegen and Node/Chrome public-SDK interoperability, and full product E2E
witnesses (`tests/first_inference.py` and
`NorthExtensions/scripts/c10_dogfood/run.py` using deterministic local
fixtures). Durable retained results remain unsupported by contract.
