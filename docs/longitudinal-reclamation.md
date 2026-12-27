# Longitudinal identity and admission reclamation in Memory

Long-running hosts using `Memory` accumulate admission receipts, tombstones,
and closed session records. Bounded tables (`MAX_SESSIONS = 128`,
`MAX_EXECUTIONS = 128`, `MAX_TOMBSTONES = 1024`) protect memory without
silently evicting protecting tombstones. Without explicit epoch retirement,
sustained workloads eventually hit `StoreError::Limit`.

This slice adds explicit, monotonic generation-based reclamation in
`north-runtime` and `north-store-memory`. It preserves idempotency and
fail-closed safety without adding background timers or changing SQL storage.

## Scope and limitations

- Implemented for `Memory` and `PersistentMemory` (`north-store-memory`).
  `Memory` remains `Durability::Volatile` by default.
- `PersistentMemory` provides an optional local checksummed WAL and atomic
  checkpoint profile (`Durability::Persistent`) with exclusive directory
  locking, fail-closed corruption handling, and wall-clock TTL expiry across
  restarts.
- `north-store-sql` is unchanged; all generation `Store` trait methods default
  to `Err(StoreError::Unsupported)` and `supports_generations()` defaults to
  `false`.
- Generation watermarks are stored per owner scope in a bounded table
  (`MAX_SCOPES = 256`). Exhausting that table returns `StoreError::Limit`.
- `north-daemon` exposes a `durable_journal` hook for injecting a RAEP
  `DurableSessionJournal<NorthDomain>` into `ProtocolServer`. Stock `northd`'s
  default persistent RAEP journal awaits merging and pinning the companion RAEP
  `PersistentJournal` PR (`JeanVydes/RAEP#22`).

## Monotonic generation floors

`AdmissionGeneration(u64)` represents an explicit monotonic epoch (default
`INITIAL = 0`):

- `Submission::with_generation` binds an execution submission to an epoch.
- `Store::create_in_generation` and `Store::create_with_agent_in_generation`
  bind session creation to an epoch.
- `AdmissionGeneration::next()` uses checked arithmetic and returns `None` at
  `u64::MAX`. Epochs never silently saturate or wrap.

Every owner tracks three monotonic floors in `ScopeWatermark` (allocated on
first retirement; unretired scopes implicitly start at `INITIAL`):

- `scope_floor`: minimum generation for all session creates and submissions
  under the owner (raised by `retire_scope`).
- `closed_floor`: minimum generation for new session creates and submissions
  referencing absent/retired sessions (raised by `retire_closed_sessions`).
- `sessionless_floor`: minimum generation for sessionless submissions (raised
  by `retire_sessionless_generation`).

Each `Session` stores its creation `generation` and its own
`generation_floor`, which initializes to the session's creation `generation`
(never below it) and advances monotonically via `retire_session_generation`.

## Fail-closed enforcement

Frontier checks execute **before** receipt or tombstone lookup:

1. Submissions below `scope_floor` return `StoreError::Retired`.
2. Sessioned submissions below the session's `generation_floor` (when present)
   or below `closed_floor` (when absent/retired) return `StoreError::Retired`.
3. Sessionless submissions below `sessionless_floor` return
   `StoreError::Retired`.
4. Session creation checks `scope_floor` before replay lookup; exact replay of
   an existing open session still succeeds while `generation >= scope_floor`.
   New session creation below `closed_floor` returns `StoreError::Retired`.
5. Receipt equality compares `fingerprint`, `retention`, and `generation`.

Because retired generations are rejected before lookup, evicted tombstones can
never become fresh work.

## Guarded atomic reclamation

All four reclamation methods validate before mutating any state:

- `retire_session_generation(owner, session, new_floor)`: rejects missing
  sessions with `StoreError::Missing` and floor regressions with
  `StoreError::Conflict`. Expires elapsed `Ready` retained slots first, then
  rejects with `StoreError::Conflict` if any non-terminal execution or live
  retained slot (`Reserved` or `Ready`) remains below `new_floor`. Removes
  terminal records and tombstones for that session strictly below `new_floor`
  and raises `session.generation_floor`.
- `retire_sessionless_generation(owner, new_floor)`: same guards for
  sessionless work of `owner`; raises `sessionless_floor`.
- `retire_closed_sessions(owner, new_floor)`: rejects floor regressions
  below `closed_floor` or any candidate closed session's
  `max(generation, generation_floor)` with `StoreError::Conflict`. Targets
  closed sessions of `owner` with `generation < new_floor` that have no
  executions or tombstones with `generation >= new_floor`. Fails closed if any
  candidate owns non-terminal work or a live retained slot. Removes the closed
  sessions and their terminal evidence and raises `closed_floor`.
- `retire_scope(owner, new_floor)`: rejects if `new_floor` regresses below
  `scope_floor`, `closed_floor`, `sessionless_floor`, or any owned session's
  `generation_floor`. Rejects if any session below `new_floor` still owns an
  execution or tombstone at or above `new_floor`, or if any non-terminal or
  live retained work remains below `new_floor`. Removes matching sessions,
  terminal records, and tombstones and raises all three owner floors to at
  least `new_floor`.

## Host and daemon boundary

`north-runtime` provides the backend-agnostic `GenerationPolicy` and
`GenerationCoordinator` wired into `Supervisor::start_with_policy`.

- `Supervisor::start_with_policy` hydrates persisted floors and open-session
  epochs from `Store::generation_watermarks(owner)` after startup `recover()`.
- Automatic rotation occurs when fresh admissions, retained bytes, or
  generation age cross policy thresholds, or when closed sessions cross
  `max_closed_sessions_per_generation`.
- Before rotating or admitting fresh work without an explicit generation, the
  coordinator probes sealed unretired generations via `Store::receipt` so
  replays return the original execution and mismatches fail with `Conflict`.
- RAII `AdmissionLease` pins prevent retiring generations with in-flight work.
  On `StoreError::Conflict`, reclamation steps down to older eligible floors
  so live retained results remain protected while older terminal evidence
  retires.
- Explicit caller generations (`Submission::with_generation`) are preserved
  verbatim through `BoundModel::commitment` and rejected with `Retired` when
  stale.
- In `north-daemon`, `[storage] backend = "persistent-memory"` selects
  `PersistentMemory` inside a private absolute directory (Unix mode `& 0o077 == 0`),
  without requiring `stock-sqlite`. Explicit `[generation]` settings fail
  startup if the selected store returns `supports_generations() == false`.
  When `[generation]` is omitted on a generation-supporting store,
  `GenerationPolicy::default()` is enabled automatically.
- Generation assignment and retirement remain strictly host-owned policy
  decisions and are never chosen by RAEP clients.

## PersistentMemory (optional local durability)

`PersistentMemory::open(dir, limits)` reuses `Tables` from
`north-store-memory` without SQL:

- Acquires an exclusive advisory lock on `memory.lock` (`PersistenceError::Locked`).
- Stores a SHA-256-checksummed `checkpoint.json` (`format_version = 1`) and
  incremental `wal.log` frames with contiguous sequence numbers and SHA-256
  checksums.
- Stages mutations before syncing each WAL frame with `sync_all()` and commits
  to RAM only after durability succeeds (retaining caller buffers on failure
  during `CompleteRetained`).
- Compacts atomically into `checkpoint.json` every 64 committed operations
  (`checkpoint.json.tmp` -> `sync_all()` -> `rename` -> directory `sync_all()`
  -> truncate `wal.log`).
- Fails closed with `PersistenceError::Corrupt` on bad checksums, truncated
  frames, sequence gaps, or unknown versions without deleting or rewriting
  files.
- Enforces elapsed wall-clock TTL for `Slot::Ready` on reload (expiring slots
  whose TTL elapsed or when the wall clock moved backwards).

## Error mapping

`StoreError::Retired` maps through `SupervisionError::Retired`,
`GenerationFailure::Retired`, and `FailureCategory::Retired`:

- `north-daemon` control/host wire paths report `RuntimeError::Conflict`
  (`admission generation retired` / `generation-retired`).
- `north-daemon` inference mapping reports `InferenceError::ExecutionFailed`
  with a typed `RetiredCause`.

See also [retained-results.md](retained-results.md) for retained payload
budgets, expiry, and disclosure semantics.
