# North engineering instructions

Use English for all engineering material: source identifiers, comments and Rustdoc, diagnostics and CLI output, documentation, generated project material, scripts and test documentation, commits, pull requests, and reviews. Use consistent technical terms; do not maintain a second language version. The only language exception is the three immutable historical source documents under `docs/mandate/`. Preserve their exact bytes. Test data that deliberately exercises Unicode, and externally defined literals and identifiers, are not project prose.

Read the [architecture](ARCHITECTURE.md) and the applicable [traceability](docs/traceability.md) row. The English engineering documents state the current contracts; consult the historical sources for provenance and check a conflict against the original source and its later addenda. Document the decision, owner, consumers, rejected alternatives, and evidence. Do not change a shared contract without the orchestrator and an independent reviewer. First identify the existing symbols, owner, consumers, behavioral difference, alternatives, proposed contract, invariants, and cross-cutting impact. Give each delegated agent the relevant sources, this English-only policy, and an explicit ownership boundary. Do not change the Git identity or delegate Git writes. Norte, RAEP, ICR, and Norte Code are read-only references; do not write to those checkouts.

## Reuse existing implementations

Before adding or changing a contract, mechanism, or adapter, inspect existing
implementations in Norte SDK (native types, tools, and adapters), RAEP
(identities, lifecycle, protocol, and recovery), ICR (provider knowledge),
North (supervision, authority, and storage), NorthExtensions (composable
behavior), and frozen Norte Code #39 at `5d6fb79a` (algorithms, security
invariants, tests, and known limitations).

In the PR, cite each applicable source by path or symbol and exact revision
or released version. Record whether you reused, adapted, or rejected it and
why. Briefly explain which sources do not apply. Reuse implementations by
dependency when their semantics fit; fix missing guarantees at the owning
boundary. Never modify a frozen reference.

## Design and scope

- Search before adding a type, trait, module, feature, crate, utility, command, layer, or dependency. Reuse equivalent semantics, not accidental similarities. Avoid proxies and re-exports that merely hide a boundary.
- Use concrete types and generic signatures for operations. Prefer associated types for contracts fixed by the implementation; erase types only at a genuinely heterogeneous boundary. Keep adapter-specific parsing, Serde, Schemars, RAEP, and SQL out of the domain. One lifecycle and one owner per mutation and contract. No built-ins, UI, agent loops, policy orchestration, or legacy bridges. Native extensions are permitted only through the generated-composition mechanism in [docs/extensions.md](docs/extensions.md); that mechanism supersedes the previous plugin prohibition for that narrow purpose only.
- Give distinct IDs private fields and validating constructors. Use exhaustive enums for closed states. Avoid Boolean modes, strings for known semantics, invalid flag/optional combinations, sentinels, and untyped dates or units. Do not bypass constructors through normalization or deserialization. Use standard or domain types for absence, errors, sizes, time, and counts. Remove dead code, unnecessary aliases and wrappers, and duplicate behavior.
- Do not author dynamic JSON, including renamed, inferred, or equivalent usage, untyped maps, and `to_value`, `from_value`, or `json!`. Use concrete parameters and narrow DTOs. Use Serde only at I/O; keep bindings imposed by upstream inside the adapter. Give every opaque payload an owner, size limit, purpose, and lifetime; never use one as a universal API. Derive schemas from codec definitions, not a parallel table.
- Preserve typed error categories and causes (invalid, unavailable, unauthorized, scope, conflict, saturation, timeout, cancelled, unknown, internal/protocol) without disclosing private data. Redact credentials. Avoid predictable panics, unchecked indexing and overflow, and saturation that breaks uniqueness. North forbids unsafe code; do not propose an exception without an ADR, encapsulation, and review.
- Do not build God Objects, service locators, universal contexts, or facades that aggregate independent responsibilities. Supervision owns admitted work and its lifecycle guarantees, not sessions, bindings, registries, configuration, resources, tools, interactions, or authorization policy. Pass only the capability each consumer needs. Prefer an existing narrow interface or concrete generic dependency over a new manager or forwarding facade. A material change to supervision's public surface or shared dependencies requires a semantic ownership justification and independent architectural review. Keep one authoritative lifecycle; do not create supervisors per model, provider, session, or operation to evade a boundary.
- Keep interfaces private by default. Document the semantics of public items and modules: preconditions, ownership, cancellation, lifetimes, units, bounds, failure, and recovery. Use idiomatic Rust names and standard traits when suitable. Derive traits, including `Clone`, only when they reflect the contract. Avoid changelog comments and duplicated journals.
- Give tasks explicit ownership. Do not hold global locks or guards across awaits, silently detach work, create unbounded queues, copy entire inputs unnecessarily, or block the async executor with synchronous work. Enforce actual bounds for bytes, items, time, traversal, fanout, and memory. Do not dispatch after failed persistence or admission or retry an indeterminate effect.
- Keep the host authoritative, scope credentials, separate reads from writes, and test revocation and fencing deterministically. A checkpoint or passing tests do not prove unrelated properties. Test fixtures do not install product plugins, use live credentials, or call live providers in CI.

- Prioritize the [storage boundary correction](docs/storage-correction.md) before expanding the daemon or stabilizing extension contracts. Only composition may construct concrete storage. Memory and SeaORM are independent consumers of public runtime contracts. Keep async storage semantic, cancellable only with a specified outcome, and bounded; no synchronous wrappers around SeaORM, universal backend contexts, or parallel lifecycle. Do not claim relational engine support without real-engine conformance.

## Enforcement and verification

Every package inherits `[lints] workspace = true`. Keep the central policy for `missing_docs`, forbidden unsafe code, `unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented`, `unreachable`, `indexing_slicing`, and `arithmetic_side_effects`, with Clippy all/pedantic and `-D warnings`. Document, justify, and verify any permitted local exception. Require one exact, canonical [Norte SDK Git revision](docs/references.md#current-norte-sdk-source), real ICR integration, and a CLI isolated from the runtime, daemon, and store. Check imports and dependency versions, aliases, targets, features, and build/dev edges.

## Test location

`src/` is production code. Put every new test under `tests/`: no new inline test modules and no test-only files under `src/`. Do not extend an existing in-source test suite; keep fixtures and test utilities under `tests/` too. Test through public contracts, and never widen production visibility only for a test. Existing in-source tests stay until their deferred migration, which is not a precedent for adding more.

## Provider and model identity

`ProviderId` and `ModelId` are independent values everywhere: configuration, serialization, resolution, persistence, composition, fingerprints and execution. Name a model with `ModelRef::new(provider, model)`; never concatenate them or parse a combined string, and never add a delimiter that makes one half ambiguous. Both halves may legitimately contain `/`. The native model identifier transmitted to a provider stays intact. ICR's `ModelKey` and `OfferingId` remain opaque in their own domain and are never parsed to extract a provider or model.

Use `scripts/verify.sh` as the local and CI entry point. Add a gate when introducing its surface; an unwritten check is not evidence. Check formatting, strict Clippy for every package, feature and target, Rustdoc and doctests, unit/conformance/integration/binary tests, lockfile, effective dependency graph per source/kind/target/feature, versions and inherited lints, source quality, dependencies/advisories/licenses, documentation and schema freshness, and clean packaging. Do not disable checks to remove a failure. Aim for roughly 40 lines per function and 300 physical lines per file. Document, bound, assign, and time-limit exceptions; do not exempt entire directories or split code into forwarding modules. Automate demonstrable conditions and use independent review for what remains. Use Clippy disallowed methods/types/macros, compile-fail tests, and graph checks; a text search does not prove a semantic property.

Use discriminating tests with independent oracles. Unit tests may use `cfg(test)`; end-to-end tests use public interfaces and the same implementation as production. Drive races deterministically, exercise the real binaries, and distinguish fixtures from live runs. Do not widen APIs to inspect private implementation details. Generate documentation from contracts and fail CI on drift. Report only gates actually run against the stated revision.

## Git and review

Work only in North. Use the configured human Git identity, without overrides or aliases, and the correct GitHub account. Do not add generated `Co-authored-by` trailers or attribute commits to Dot, bots, or invented identities. Preserve legitimate attribution and licensing. Subagents do not commit, push, or merge. Verify the full commit message and identity before committing and the whole range before pushing. Keep future commit messages, pull request titles and bodies, and review text in English. Never rewrite history to change its language.

Use small pull requests, each scoped to a decision or executable increment.
Do not force push, write directly to `main`, create a permanent dev branch,
or publish releases, tags, or packages. Delete branches or worktrees only
after verifying their contents are integrated or otherwise preserved.

Follow the mandatory [W19 review and integration procedure](docs/acceptance.md#w19-review-and-integration)
for every change, including documentation. Preservation alone never authorizes deletion.
