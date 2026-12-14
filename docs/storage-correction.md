# Storage boundary correction

This correction supersedes the three-crate topology and fixture-only Memory
disposition in the first vertical decision. Storage cutover remains a
prerequisite for stabilizing extension contracts.

## Verified scope through `64db129`

The public asynchronous `Store` port supports the independent, volatile
`north-store-memory` adapter and the SeaORM adapter. Memory runs the
supervisor in process; it is not a daemon option or a restart guarantee.
Both SQLite implementations use the same generic daemon runner.

- [#15, `f5d3420`](https://github.com/JeanVydes/North/actions/runs/49405204467):
  the same `tests/storage_contract` suite ran against file-backed SQLite,
  PostgreSQL 17.7 and MySQL 8.4.7. The [CI workflow](../.github/workflows/verify.yml)
  runs `sh scripts/verify.sh` with disposable services and checks all three
  named results. The Linux daemon still defaults to rusqlite. SeaORM SQLite
  requires the `north-daemon/seaorm-sqlite` feature, explicit
  `storage_backend` selection (`seaorm-sqlite`) and a
  [provisioned, sealed store](../crates/north-daemon/SEAORM-SQLITE.md).
  `python3 tests/first_inference.py --seaorm-sqlite --usage-recovery`
  exercises real binaries with a local SSE fixture: after restart, usage
  survives and the execution remains indeterminate without a second send.
- [#19, `7a63b6a`](https://github.com/JeanVydes/North/actions/runs/49406658732):
  on PostgreSQL and MySQL, a mutation holds the ownership guard through
  commit. Concurrent release and claim fail while it is held. A stale epoch
  cannot admit work or scan pending work; killing the owner does not
  authorize takeover. These are adapter tests, not daemon support or
  fencing of external effects.
- [#21, `fa7cede`](https://github.com/JeanVydes/North/actions/runs/49410060975):
  the daemon subscribes to shutdown signals before reporting readiness.
  `python3 tests/first_inference.py --seaorm-sqlite --ready-shutdown`
  exercises immediate shutdown, not recovery after a crash.

Still required: verify migration by reopening legacy data as typed domain
values before retiring the default adapter. A byte copy or a comparison of synthetic fixtures is not a migration.
Remote daemon use requires secure provisioning, credential and TLS
validation, and an explicit recovery policy for stranded ownership.
Independently witness durable admission at SDK entry. Domain restart and
live replay do not prove safe recovery of a prepared RAEP submission before
North admission. Durable RAEP recovery remains disabled.

## Historical baseline

At North `040cf8e`, `north-runtime/src/store.rs` owns the synchronous semantic
port; `supervisor.rs` calls it through `spawn_blocking`. SQLite, its schema and
lease live under `north-daemon/src/store`; `wire/host.rs` names the concrete
store in operational code. Memory lives in runtime integration tests. PR #4
narrows observation; #5, now integrated, adds a bounded SQLite busy wait
and a rollback witness; #6 shares
inference and cancellation scenarios across Memory and SQLite. Preserve that
evidence on the corrected architecture; do not expand the old concrete path
or depend on a draft PR without checking integration and the exact head.

## Reference audit and first decisions

Frozen Norte Code `292991c9` supplies useful precedents: the async
semantic port (`norte-code-core/src/store.rs:322`), separate Memory and
relational crates, private relational entities
(`norte-code-store-sqlite/src/entity.rs`), transaction ownership
(`src/lib.rs:154` of that crate), explicit construction
(`norte-code-raep/src/storage/open.rs:67`), and shared directory
conformance. Reuse these boundaries, not its broad dynamic storage
bundles or string errors, Service dependency aggregation, SQLite-specific
graph queries, previous asset migration, or session/media model. Its
SQLite-only SeaORM 2 configuration does not establish portability.

Independent audits of North found three issues that influence the design:

- `Supervisor::cancel` can commit cancellation in blocking work, then
  lose its caller before it signals the live task. Keep accepted
  mutations and their follow-up under a retained lifecycle owner.
  Receipt and observation reads must not exhaust permits needed for
  settlement. An expired shutdown deadline is not proof of quiescence.
  North now retains accepted cancellation work through commit and signaling
  with a bounded, separately tracked slot. Dispatcher admission does not
  consume that slot. Shutdown closes registration and waits for accepted
  cancellation work, which does not imply all requests succeeded or that
  an adapter stalled in I/O can be forced to stop.
- The baseline revision check and session admission versus close rely on
  the SQLite immediate transaction plus exclusive writer lease. The
  relational cut needs an update guarded by scope, expected revision,
  and valid ownership, with the observation committed atomically. Both
  admission and close must serialize at the same session authority.
  Portable uniqueness must distinguish absent session from present ID;
  identifiers must compare byte-exactly despite database collations.
- PR #6 proves shared inference semantics but does not witness durable
  state at SDK entry for SQLite. The revised suite needs an independent
  view at the actual effect boundary and cross-connection scheduled
  races. An unchanged store after a rejected write is a separate test
  from a committed transaction whose response is lost.

Confirm borrowing and cancellation with an external consumer before
stabilizing the API. Attribute progress permits explicitly instead of
adding another executor or supervisor.

Historical dependency probe: [SeaORM 1.1.20](https://docs.rs/crate/sea-orm/1.1.20/source/Cargo.toml)
with defaults off, Tokio plus macros and only intended SQLx drivers.
Released SeaORM 2.0.0–2.0.4 declare Rust 1.94. North formerly required
Rust 1.89; the current floor is Rust 1.94. The standalone Linux probe
compiled three SQLx drivers on Rust 1.89 but passed advisory checks only
with PostgreSQL alone. Bundled SQLite (RUSTSEC-2026-0459) and MySQL
(RUSTSEC-2023-0071) failed. SQLx SQLite 0.8.6 also conflicted with
rusqlite 0.43 over the native SQLite link. That probe is not the merged
graph: SeaORM 2.0.4 and SQLx 0.9.1 coexist with rusqlite 0.43.0 using one
`libsqlite3-sys` 0.40.0 in [Cargo.lock](../Cargo.lock). The Rust 1.94
floor does not authorize advisory exceptions.

Review MySQL binary sizes and collations, TLS for remote connections,
and dependency advisories with each driver enabled. [SeaORM's 1.1 migration documentation](https://www.sea-ql.org/SeaORM/docs/1.1.x/migration/writing-migration/)
limits automatic migration atomicity to PostgreSQL. SQLite and MySQL
therefore require explicit interrupted-migration validation and
fail-closed startup, not the assumption that a migration rolls back.

## Required boundary

The target is one runtime, an independent Memory adapter, an independent
SeaORM relational adapter, the daemon, and the CLI. The adapter package
names are `north-store-memory` and `north-store-sql`; do not add another
contracts or composition crate by symmetry. Adapters implement public
runtime contracts without private access. An external host that supplies its
own store must link neither daemon nor adapters. Runtime and CLI cannot
reach storage implementations transitively, and adapters cannot depend on
daemon or CLI. Only the explicit composition entry point may construct
concrete stores. Separate selection, validation, construction, and use:
generic operational consumers get only the required capability. No universal
backend enum, service locator, registry, storage manager, or parallel
dispatcher. Each adapter owns concrete typed configuration and explicit
credential resolution with redacted diagnostics; no generic dynamic
configuration or simultaneous plugin configuration redesign.

The daemon runner and RAEP operational adapters accept a public `Store`.
Validated runtime settings carry the listener, owner, authorization
credential and budgets, not database configuration.
Observation receives only a scoped reader, and carrier authentication
receives only identity and admission-gate state; neither obtains the full
supervisor.

Memory is a real volatile adapter, not a SQL emulator. It preserves
applicable isolation, consistency, and atomicity within the process and
cannot advertise durability across restart. SQL entities, queries, indexes,
constraints, migrations, pool management, dialect locking, and typed error
translation stay inside the relational adapter. Prefer a common
implementation with justified backend-specific mechanisms, not a
SQLite-shaped common path or three copied implementations. SeaORM is
required, using its asynchronous API. Audit released versions, supported
features, effective dependency graph and migrations at the Rust 1.94
floor before pinning. Support is demonstrated on real engines, not by
driver availability; verify SQLite, PostgreSQL, and MySQL separately.

## Asynchronous design review

The asynchronous transition uses borrowed, statically dispatched `Send`
futures with typed associated errors. It removes unconditional blocking
tasks from the runtime. Startup awaits bounded recovery before exposing
the dispatcher. Generation, cancellation and their settlement keep one
lifecycle; the cancellation tracker retains accepted work after caller drop.
A dropped session mutation or incomplete startup is not evidence of
non-commit. Reconcile before assuming absence, and keep recovery exclusive.

The legacy rusqlite adapter remains a **temporary** blocking implementation.
Only that adapter offloads work, with separate fixed one-slot read and mutation
lanes and a single existing lock for the connection. A dispatched blocking
call retains its slot and database lease even if the waiter drops. Async
waiters hold no blocking thread; current daemon ingress bounds their number.
This prevents a backlog of blocking workers. It does not provide cancellation
of an in-flight SQL call, a separate connection reserved for settlement, a
bounded filesystem wait, SeaORM support, or the final storage architecture.
SQLite read-versus-write locking and asynchronous pool fairness must be
proved by the relational migration, not inferred from this checkpoint.

Keep borrowed, statically dispatched futures and add erasure only
at a boundary that demonstrably needs it. Resolve Send, Sync, lifetimes,
pool exhaustion, deadlines, resource limits, quiescent shutdown, and
continuing settlement under contention. Do not hide asynchronous database
work behind block_on, nested runtimes, unnecessary threads, synchronous
channel shims, or a global serialization lock. A dropped future must not be
treated as proof of rollback. A mutation that may have committed needs
typed failure and reconciliation under the existing lifecycle owner,
including when the caller loses its response. Keep transactions closed
before external inference or work; never repeat an indeterminate effect.
Do not stabilize a public Store API before this review.

Atomic admission includes authority and scoped receipt semantics. Preserve
idempotency, CAS, monotonic revisions, consistent observations and usage,
valid lifecycle, session-close ordering, fencing, bounded recovery with
exclusive ownership, retention, settlement and cancellation. Distinguish
durable commitment from confirmed effect, and keep the RAEP delivery journal
separate from North's authoritative state. Establish consistency explicitly
without assuming a shared physical database or unconditional separability.
No extra journal or recovery authority, and no claim that this migration
alone closes RAEP fencing or recovery.

## Evidence and cut order

1. Audit the current exact head and open PRs, and audit frozen Norte Code
   (contracts, backend crates, injection, SeaORM, entities, migrations,
   transactions, and conformance). Separate reusable choices from legacy
   dependencies, representations, and mechanisms that do not apply.
2. Independently review the asynchronous contract and dependency boundaries.
   Make a separately reviewable Memory cut; then construct the relational
   adapter and inject both through the same lifecycle. Do not deliberately
   ship two active SQL paths.
3. Run one reusable conformance suite against production Memory, production
   relational adapters, and an external implementor. Run the same models,
   requests, events, and equivalent fault schedule. Include competing
   admission and idempotency, revision conflicts, session close versus
   admission, concurrent settlement, read consistency, recovery ownership,
   saturation, cancellation, faults before/during/after commit, process
   restart, usage and no duplicate external effect. Separate portable and
   durable checks; engine-specific tests only supplement. Record an exact
   revision, command, backend/version, evidence, and limits. Untested or
   unjustified engines remain pending or experimental.
4. Remove direct rusqlite, obsolete tests and duplicated paths in the
   cutover. Document incompatible formats and fail closed; no automatic
   deletion or speculative legacy migration. Update architecture, diagrams,
   acceptance and graph checks across target, alias, feature and transitive
   edges. Verify the entire workspace and real binaries, then obtain
   independent review of the code and guarantees before accepting the cut.
