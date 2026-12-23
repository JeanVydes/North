# Audited references and phase 0 decisions

| Project | Source identity | Relevant evidence |
|---|---|---|
| Norte SDK | Active pin c9ce7b4c64aa18d62ddfce439d55dd9ae3f17f82; historical crates.io 0.1.0 source 5303862eed36aa4bc142e9e96d5c0244d1ddc1fb; engineering policy at 8453513 | HTTP vendor and service; core capabilities, descriptors, checks, layers, stream folding, domain parts, and usage; AGENTS.md, clippy.toml, and dependency graph, ownership, and attribution scripts. |
| RAEP | Active pin 8680f68d60c5a07b10c50a63a688ab5a44658110 (host-reconciled operation results and delivery authorization); previous pin 5c42b87a85cf28968bc4d3cbe611d9690a373d70 (typed extension-content codecs); previous cohort pin d91a7857bf7b2bbcf31fea8344ac5a474fe4b8c6; original baseline b086a9bd4074fc854b6373781d1b818ea224f4bb; PR #3 independently evaluated at 7416b363da6e7f50264d3dee6cb5f8e86b0b512a | rfc.md §§4, 9–12; raep-ports runtime and journal; raep-server operations and dispatch; raep-client receive and recovery; scripts/verify.sh and check_dependencies.py. |
| ICR | 833f4da295f247fd297dc079836c9fad1c9dc20a; registry tree 5986153e3f31f581878264aa38867e8b6e9aecad | Cargo.toml and lockfile; registry/mod.rs and resolution/{contract,mod,outcome}.rs; semantic quirk categories, Knowledge states, snapshot, and attribution scripts. |
| Norte Code | PR #39 frozen at be34c802cbc8921615887e015dd45b4d65ccf52d; read-only history | AGENTS.md; core store and commit; agent service/effects and request_projection; client replay_state; RAEP managed expired/workspace_scope, conformance/restart/quarantine; CLI service/test; architecture_check. |

See the [Norte SDK reuse audit](norte-sdk-reuse.md) for the current inventory and the [supervision boundary](decision-0008-supervision-boundary.md) for the concrete lessons from Norte Code.

## Test the lessons without porting legacy code

- store/commit and store_conformance demonstrate CAS and rejection without mutation. A3 preserves those invariants without exposing SQL, wire types, or Value. journal_recovery tests acceptance before streaming, reopening, missing head, and bounded handling of corruption. Persist generic effect facts rather than lists of names. Never report success after settlement fails.
- The frozen Norte Code host/service_events had already unified event emission. North does not port that path. History, authorized projections, and provenance are distinct from the delivery cursor. Do not replay from best-effort channels.
- replay_state and expired show, respectively, that a confirmed position does not reconstruct open messages and that a new client receives ReplayUnavailable after the tail is reclaimed. restart demonstrates an unacknowledged terminal, not recovery of active inference. Use scoped keys, quarantine inconsistent identities, and bound reconciliation. Never re-execute on reconnect.
- CLI process and service management: a successful HTTP response does not prove readiness. Manage only a local instance with a strong identity, private state, and a fixed path. Do not kill by PID, perform generic argv scans, or read a whole log to return a few lines. Bound reads by bytes. One shutdown deadline covers closing admission, signaling, joining, settlement, and the exporter, not just stopping the server.
- The SDK fold accepts usage, metadata, and continuity after Finish. Drain in accordance with the contract before settlement. Snapshots are not deltas. Preserve absent values and use checked aggregation; cache usage is a subset of input. Header and idle timeouts do not establish an overall deadline. Use TransportPolicy::without_retries when the test must witness exactly one attempt.
- Exact fencing: RAEP #3 applies only to a live response handler. A current lease without try_admit_once does not order admission against controller takeover. Retain exact host proof and do not silently change the Git pin. Effective protected V2 remains blocked without accepted upstream support and proof of precise ordering by the host. The first slice does not advertise this capability.
- Adapt the discipline of all four AGENTS.md files, not their merge permissions or the legacy Value exception. Check resolved graph IDs and features; cargo metadata --no-deps is not proof. Allow reqwest as a transitive dependency of the official carrier, not as a separate inference HTTP client. Inspect complete commit messages, not just subjects or known bot names. Independent review recommendations cannot change Git or identity.

## Current Norte SDK source

The 2026-12-15 direction supersedes the original crates.io requirement in
[mandate §20](mandate/00-fundacion.md) and the historical registry override
in [decision 0001](decision-0001.md) and [decision 0007](decision-0007-sdk-native-supervision.md). North and embedded ICR now use the
canonical Norte Git repository at `c9ce7b4c64aa18d62ddfce439d55dd9ae3f17f82`.
ICR uses the same Norte revision. [ICR #14](https://github.com/JeanVydes/ICR/pull/14) records the OpenAI and SubQ Chat Completions and Responses routes relative to their service bases. Its materialized registry snapshot digest is `3b1d173f69c7b0300c45cecfe8cf10d5b5234d126eb8853f0fcf4ac5c1b054f9`. The dependency pin does not change North's executable binding or authorize a destination.

Update reviewed Norte main through a full explicit SHA in manifests and
the lockfile. Reject mixed, duplicate, or unexpected sources, including a
different resolved commit even when the declared revision matches. Keep the
same SDK package identity across normal and test dependencies and ICR.
Do not use a source patch or a moving branch.

## Historical ICR compatibility proof

The following records the phase 0 experiment and its proposed boundaries,
not current setup instructions. Its SDK source choice is superseded above.

Run this disposable test outside the new repository. Archive ICR 5d4c798 with `git archive`. In the consumer's root manifest, override the upstream Norte Git source with `[patch."https://github.com/JeanVydes/Norte"]`, specifying the exact published versions of norte and norte-types, `=0.1.0`. Do not use `[patch.crates-io]` or unpublished code. Run `cargo update -p norte --offline`, `cargo test --offline -p icr -j 4`, and `cargo build --offline --locked -p icr-cli`. An Astra reviewer reproduced 281 passing tests on Linux with Rust 1.100.1. All four Norte packages came from one registry source with no Norte Git dependency. ICR resolution for offering openai/gpt-6.3-astra, surface openai/responses, operation generation, and as_of 2026-12-14T09:00:00Z returned 10 facts and 36 provenance references. This does not verify North's final dependency graph or inference path. See the [acceptance ledger](acceptance.md) for what the actual North implementation verifies under W05 and W07.

**Proposed decision:** Consume an exact ICR revision in-process with an explicit registry substitution. Enforce it with lockfile and cargo metadata checks and a test of real conditions. Do not use `[patch.crates-io]`, publish crates, or adopt a CLI that treats every condition as unrestricted. A separate ICR product with typed, validated output is a contingency only if future releases prevent a single-source graph. Do not fall back silently.
