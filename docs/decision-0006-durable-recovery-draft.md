# Decision 0006 (draft): durable reopen without new effect authority

**Proposed W13 deployment contract, not enabled.** Analysis baseline North `f3a0ff5`,
[RAEP b086a9bd4074fc854b6373781d1b818ea224f4bb](https://github.com/JeanVydes/RAEP/tree/b086a9bd4074fc854b6373781d1b818ea224f4bb),
wire 2.0. MUST constrains this proposal only. Not approval, a capability
change, a release or closure of [W13](acceptance.md).
[Decision 0003](decision-0003-live-retention.md) covers live retention only.
See [§§24–27, 52](mandate/00-fundacion.md), [§§104–106](mandate/01-rust-y-storage.md),
[typed boundaries](mandate/02-generics.md) and [A3–A7](../ARCHITECTURE.md).

## Decision and scope

Implement the existing `raep_ports::DurableSessionJournal` in the daemon
adapter, **not** a second replay engine or a journal in north-runtime.
RAEP owns stream positions, protocol receipts, interaction claims, retention,
and replay. North owns execution identity, authorized admission, revision
CAS, settlement, usage, and canonical observations. Both keep separate typed
contracts, even when an adapter stores them together. The required guarantee
is recoverable exclusion between fresh admission and sealing, not a physical
database layout. One private SQLite file and transaction implement that
guarantee in the disposable witness below; they are not port requirements.

Memory, durable domain storage, and durable RAEP recovery are distinct
capabilities. Memory supports the same supervisor, lifecycle, and authority but
only commits for the life of the process. A durable domain store must preserve
its receipts, causal state transitions, and recovery data. Installing a durable
RAEP journal requires the independent RAEP contract and a coordinated admission
boundary that proves the original effect was admitted, excluded, or still
unknown. Do not advertise this capability from host durability alone. The
current proposal covers one cooperating local daemon, one owner and scope,
and text Submit only, without distributed failover, automatic continuation,
or a new client.

North `wire.rs::prepare` currently installs a volatile server. RAEP
`raep-server/src/server.rs::with_durable_journal` adds DurableRecovery to
installed capabilities. Filtering Hello alone does **not** disable recovery
behavior. Never install a partial journal on the production path. Test a
private composition first. No upstream change is necessary for this scope.

## Why a stable key alone is insufficient

- In RAEP `raep-server/src/attach.rs:29–62`, Existing checks session access,
  then prepares and resumes **before** retention and binding. Even Observe,
  including one rejected for a gap, can reach `recovery.rs::resume_session`.
  This watches accepted work and re-reserves prepared submissions, calling
  ordinary `ExecutionControl::submit`.
- `bound.rs::dispatch_bound` sets stable-key retry for initial Submit too.
  `reservation.rs::reserve_effect` returns Reserved for new or reclaimed
  work. `reservation/submission.rs::bind` retains unsettled submissions in
  memory during **this** process too. Its `context` and
  `raep-ports/src/runtime.rs::InvocationContext` carry key, fingerprint
  and original negotiation, not recovery origin, fence or grant. Neither
  Reserved, retry flag, Attach mode nor peer identity proves freshness.
- North `crates/north-daemon/src/wire/host.rs::submit` calls
  `Supervisor::submit`. At capacity it uses `Store::receipt`; with room
  `supervisor/dispatcher.rs::dispatch` calls `Store::admit` and spawns
  only on Fresh. Missing host rows could cause a provider call on reopen.

## One-shot bridge, private to this composition

1. **Reserve.** In the journal transaction retain the typed `OperationKey`
   (structural principal including tenant, resource, invocation), owning
   session, RAEP fingerprint, original bounded input and negotiation.
   Namespace by owner and scope. Bind Submit to the original authorized
   route fingerprint and the exact North request key and fingerprint using
   the same `wire/host.rs::identity` derivation. Never recalculate old
   intent against a replacement route. A genuinely new authorized reservation
   alone inserts a one-shot fresh marker bound to its original fence and
   local recovery generation. Missing proof never means fresh.
2. **Seal.** In the same transaction as journal `recover`, validate bounded
   work first, advance the session recovery generation even on the same
   fence, mark unfinished operations indeterminate and irreversibly seal
   prepared Submit markers against fresh admission. Renewal alone is not
   recovery. Also seal on `mark_operation_indeterminate`, including live
   settlement failures, and before reclaim of uncertain work. No transition
   back to in-flight, including direct retry, may mint a second fresh marker.
3. **Reconcile before dispatch.** Pass the original authorized context to
   the adapter behind the single supervisor admission boundary. Recheck
   host access, open session, exact operation, original binding, and
   applicable fence. A sealed or consumed marker takes the lookup-only
   path regardless of capacity. A queued candidate carries evidence, not
   permission to start. Never read a marker and then independently admit.
4. **Single writer decision.** In one authoritative commit evaluate the
   exact identities, grant, lease, generation, pending reservation, and
   marker. Honor the same open-session and uniqueness semantics as domain
   admission. An exact receipt returns the original execution, never Fresh,
   including when saturated. If no receipt exists and the proof is fresh,
   consume it atomically with the domain receipt and the Admitted execution.
   Only committed Fresh reaches the worker. The worker must still win the
   revision CAS to Start before I/O. Do not hold a writer guard across an
   arbitrary future or network call.
5. **Exclusion.** If sealing wins against a queued candidate it cannot
   insert. With a sealed unused marker, verified original namespace,
   permanent admission rows, no bypass or prior consumption and an exact
   negative lookup under that same exclusion, retain a no-start tombstone
   and return definitive `RuntimeError::Conflict`. No invented execution
   or observation. If admission won first, sealing sees the exact receipt.
   A consumed marker missing that receipt, inconsistent proof, corrupt
   state or uncertain commit is **not** proof of absence: return
   `OutcomeUnknown` or fail recovery closed, quarantine affected work and
   never send. Unauthorized peers get no disclosure. In RAEP `effects.rs`
   and `reservation/settlement.rs::settle` Conflict settles Rejected;
   OutcomeUnknown retains indeterminate work. Never turn uncertainty into
   conclusive rejection.

Retain bounded identity tombstones for the open session even after receipt
expiry; fail new admission on capacity rather than lose exclusion. Release
only on fenced quiescent retirement; never reuse session identities.
Same key with changed semantics conflicts. A **different** authorized
invocation with identical text has a different marker and may run once.
Reconciliation of the old key cannot take its receipt or suppress it.

Keep the domain `Store` contract free of RAEP and storage-engine details.
`Store::receipt` remains read-only. The composition, not the core, selects
the adapter and its qualified guarantees. No alternate path may write the
same scoped admissions without the same exclusion. Independent stores
without an equivalent coordination mechanism can provide their own
guarantees, but cannot assert definitive no-start across the boundary.
An upstream reconciliation-only callback could prevent a new dispatch;
it would not itself prove that prior work never started.

## External backend feasibility: JSONL

A cooperating single-writer JSONL backend can implement the domain contract
without SQL or runtime changes. Serialize CAS validation and append one bounded,
versioned, typed commit record per logical mutation, including state and
observation or admission and receipt together. Verify record framing,
integrity, and order, and sync bytes before acknowledging a durable commit.
Do not assume a line append is physically atomic. An uncertain write or sync
is not a rejection. On reopen, recover from a verified checkpoint and a
contiguous sequence of valid commits. Repair a tail only if it is proven
uncommitted; fail closed on inconsistent committed data. Bound record bytes,
log and replay size, and retain exact receipts. This is a feasibility
argument for the domain contract, not a shipped adapter or a durability claim.

An implementation seeking durable RAEP recovery could encode the coordinated
proof transition and admission in one recoverable commit using the same
writer authority. A separate protocol log without such coordination cannot
prove no-start. Conformance must test crash points, stale fence rejection,
bounded recovery, retention, and any checkpoint or rotation. Single-writer
locking is not distributed fencing; multiwriter or network filesystem use
is outside this example.

## Creation and quiescent close

The pinned `attach.rs::create_session` reserves a directory slot, asks the
host to commit Create, materializes the ID and records the bootstrap
receipt **before** prepare, resume and bind. A cached Create receipt
bypasses both host calls. `Existing` can also race Close after its existence
check. Require eligibility and a known original stream at both the atomic
host Create path and the journal recovery/rebind path. The startup and
same-fence reload paths must never rebind a closed session or recreate an
empty stream from a host ID alone. Preserve old volatile sessions unchanged.

The pinned `bound.rs` reserves Close as `OperationIntent::Command`, not a
distinct receipt type. Its runtime callback runs after releasing RAEP's
admission permit. After the callback, `reservation/settlement.rs::settle`
settles the journal before closing the live attachments. `JournalRecovery`
has no closed flag; a reload reconstructs the attachments. Neither a
generic command row nor an absent session proves that Close ran.

For an initially quiescent-only policy, reject a busy Close without
discarding work. In one authoritative commit boundary, match the exact callback
key, fingerprint, live lease and recovery generation; exclude other
unfinished operations, prepared Submit, pending observations/interactions
and nonterminal host work. Commit the existing host closed state and retain
the exact close proof together, without prematurely recording a RAEP
response. Normal settlement must verify that proof. If the process dies
between those commits, startup must regain the fence, validate the proof
and reconcile only that exact close receipt before serving. Preserve
uncertainty on mismatched or missing proof. This is not another session
lifecycle: the stored proof is tied to one mutation, not a new public
status. Already attached authorized readers can drain; closure neither
cancels executions nor deletes retained data. Exact response replay here
means a still-bound authorized peer; restart reconciliation does not make
the closed session attachable. Test a delayed callback crossing a
same-fence reload: the original reservation generation must match, never
a value sampled from the renewed lease. The Owned fast path does not call
the journal on each Attach; establish the no-rebind guarantee there too
without an extra unguarded check. A route that cannot prove this remains
disabled.

Require a test for Close blocked before host admission and after host
terminal but before its last journal append; then allow a new Close key
after drain and replay that outcome for an exact retransmission. Kill
after the close mutation and before settlement. Require preserved receipt,
no duplicated effect and no phantom binding through cached or cold Create
retry or an Existing request. This policy is proposed, not implemented.

## Protocol transactions and restart

- Implement all of `raep-ports/src/journal.rs`. Acquire/renew per resource
  and owner; unexpired same owner keeps its token. After release or expiry
  a strictly higher durable token fences stale writers. Check token and
  expiry atomically on every mutation. Preserve generation floor across
  remove. A file lock is not that fence. Never bypass a live foreign lease.
- `reserve_operation` classifies existing receipts before capacity; retain
  pending and indeterminate identities and respect terminal retention.
  `settle_operation` commits immutable outcome and prepared-to-pending
  conversion for Accepted/Started, with no synthetic event. Validate
  `JournalEntry`, stream, operation linkage and next contiguous sequence.
  `append` commits envelope, high-water, bounded suffix, opaque observation
  cursor, lifecycle/output and pending index together. Reuse
  `PendingExecution::advance` and independent `InteractionLedger` claims
  and settlement. Never persist Withheld. Where correlated,
  `append_and_settle_operation` combines both in **one** transaction.
- `pending_work` and `recover` require consistent bounded pending sets,
  never truncation. Restore same stream and contiguous retained tail
  through durable high-water. RAEP `storage.rs::prepare_session` and
  `restore_session` own reloading; `observations.rs::publish` appends
  before live publication. Preserve North `wire/observe.rs::Position`
  exactly: multiple wire events can advance within one host row.
- Require a verified compatibility path or fail closed on an old, partial,
  or unknown format. Volatile sessions remain ineligible for durable reopen,
  including old Create retries. Never allocate an empty stream over them.
  Record eligibility atomically at new creation; distinguish never initialized
  from lost state. Enforce encoding, backend capacity, frame, and per-session
  budgets before effects. Restrict access to prepared inputs and retire them
  after settlement. No dynamic JSON, provider credentials, or persisted bearer.

## Crash truth table

Run `Supervisor::start` / `north_runtime::recover` exclusively before serving.
`Change::Recover` is defined in `north-runtime/src/lifecycle.rs`. Journal
recovery is subsequently lazy on access. Read both axes: host Start and
terminal can race Accepted settlement; no total order is assumed.

| Last committed boundary when interrupted | Required outcome on reopening |
| --- | --- |
| Before reservation | No recoverable input or dispatch. Only a new authorized request may reserve. |
| Reservation only, even if queued | Seal; prove exclusion and reject or preserve uncertainty. Zero provider calls. |
| Host receipt Admitted, before Start | Recover Cancelled. Match original ID; no provider call. |
| Start committed, including before first byte, Active or Cancelling | Recover Indeterminate. Preserve committed text; never resend. |
| Host terminal committed, protocol settlement absent | Find original ID, settle Accepted when authorized, watch committed observations. Never execute again. |
| Accepted committed, no first event | Resume pending execution from absent host cursor, not Submit. |
| Mid-message or between Closed and Settled | Resume after exact checkpoint with same message and UTF-8 offsets. |
| Journal append committed before delivery or ACK | Replay retained original envelope, no duplicate allocation. Committed terminal removes pending atomically. |
| Storage failure or ambiguous commit | Reopen and inspect authoritative rows under fence. No inferred success or blind retry. |

## First discriminators, not a rollout

Run `raep_conformance::storage::run_storage_conformance` on a disposable
adapter namespace, plus stale-token and rollback checks. That pinned
suite acquires synthetic session IDs without North host rows and checks
port-level retirement even with pending work, followed by a fresh stream
under the active fence. It does not authorize a production Close or
permit the daemon to open a host-ineligible session. Test the deployment's
quiescence and non-reuse guards separately; do not expose bare journal
retirement to host or client code. Then use the pinned server in an
isolated process fixture. Stop after reserve before host admission;
restart with same DB and attach a clean observer. Race duplicate Submit
and a separately authorized new invocation of identical text using barriers.
Require persisted no-start exclusion, no old host row or provider call,
and exactly one execution for the new key after detach and reopen.
Repeat with sealing versus a paused queued writer in both orders,
same-fence reload, changed binding, saturation, second crash before
settlement and failed Attach. No timed sleeps as ordering evidence.

Next interrupt after a committed terminal without Close. A fresh authorized
device gets only endpoint, its credential and session ID. Attach Existing /
Observe from origin. Compare the complete retained authorized envelopes,
stream, IDs, sequences, execution and terminal independently; one provider
call total. Repeat across each table boundary, including after ACK and true
byte/count eviction. RFC §§11–12: ACK permits reclamation, not guaranteed
durable deletion. The port has no ACK callback. A retained durable prefix
may return after restart even when live replay had a gap. A fresh device
never inherits another reader's ACK. Missing required prefix means
ReplayUnavailable, not partial success. Neither gap bound nor server
high-water is an applied cursor. Post-gap bootstrap needs a separately
authorized coherent projection with verified boundary or a genuinely new
stream. It remains open, as do independent review and W10 authority tests.

## Independent review: isolated fixture only

The marker and fencing design may proceed in an isolated fixture. Before a
production binding, close three gaps:

1. A transient stop, contention, binding change or lease loss must not
   settle a previously committed host receipt as a definitive rejection.
   Reconcile exact authoritative receipts when authorized and available;
   otherwise preserve uncertainty. Do not reuse the volatile path's
   NotFound/Failed classifications for uncertain recovered work.
2. RAEP Create commits the host before journal slot creation and attachment.
   Eligibility and creation identity must be atomic and apply to old Create
   retries as well as Existing. Close must not hide unsettled work from
   all future recovery. Require fenced quiescence or an independently
   verified reconciliation route, including a crash after host close and
   before RAEP settlement.
3. An unexpired foreign lease remains held; rejection alone is not recovery
   evidence. Drive expiry with a controlled clock in the fixture and verify
   a strictly increasing token. Prove the committed terminal matches the
   original execution, exact cursor and durable pending-work removal.

An adapter conforming against synthetic IDs is not authority to advertise
DurableRecovery, and no production rollout is approved by this review.

## Private SQLite prerequisite (not the journal)

Reproduce with
`cargo test --locked -p north-daemon --bin northd store::journal_fixture`.
The separately identified disposable database is compiled only for tests
and refuses host databases. With a controlled monotonic wall-millisecond
value persisted for all test handles, the fixture verifies same-owner
renewal, foreign-owner denial, exact deadline, retirement, release and
strictly increasing global lease tokens across resources and reopening.
It checks that a regressed counter cannot mint a replacement for an extant
token, even on a second handle; it does not prove resistance to full-file
rollback, malicious disk tampering or loss of every witness.

A bounded codec stores the original encoded upstream JournalEntry bytes
as a BLOB and validates the typed session, stream, sequence and opaque
host cursor. The 96 KiB fixture budget leaves 32 KiB headroom under the
128 KiB SQLite limit; measure actual row overhead again when defining the
full schema. Withheld is rejected as a projection, never stored. This
establishes the bounded encoding prerequisite. It is not a production
migration, recovery generation bridge or DurableRecovery advertisement.

## Fenced transaction rehearsal

The disposable journal now stores a contiguous suffix and typed
prepared reservations under the same fence. Append validates the stream
and next unsigned sequence, advances the pending cursor via upstream
`PendingExecution::advance`, removes terminal pending work, and bounds
the retained suffix in the same transaction. Recovery rejects oversized
operation or pending sets before allocating them. It validates a selected
tail against the matching latest visible pending checkpoints before
changing an in-flight reservation to indeterminate, without changing
original negotiation or input. That comparison cannot prove the contents
of an evicted prefix or defend against whole-database rollback.

The fixture implements the pinned `DurableSessionJournal` port and passes
`raep_conformance::storage::run_storage_conformance` against its separately
identified disposable database. SQLite runs on a bounded blocking lane.
Resource teardown and settled-receipt expiry are distinct; only strictly
expired terminal receipts without pending work can be reclaimed. The
combined settlement/append transaction can roll back the receipt,
prepared input, pending checkpoint and retained event together. The
pinned interaction ledger persists claims independently of replay.
A non-definitive Indeterminate response cannot settle or reopen one;
the explicit indeterminate transition preserves the claim after reopen.
See `cargo test --locked -p north-daemon --bin northd store::journal_fixture::port`.

This verifies the disposable storage port, not host authorization,
cross-database exclusion, real-time fencing, migration or production
recovery. Stable-key reclamation here is only a journal transition, not
authority to dispatch an effect. The production server is unchanged.

A separate completed-terminal witness in
`journal_fixture::port::restart::completed_stream_after_process_exit`
proves exact post-exit replay using the pinned dispatcher, the real North
host/supervisor and one local Norte SDK request. The first process proves
journal and host terminal commitment, then exits without Close, ACK or
Drop. A fresh observer initially fails against the still-live lease.
With the fixture clock advanced to the persisted deadline, the new fence
restores the exact seven envelopes; old mutations do not acquire
authority. A restart-only execution sentinel remains at zero calls and
the independent listener observes no second provider request.

This test uses a private dispatcher composition with separate host and
journal SQLite files. Those files cannot establish the one-shot atomic
bridge. Do not infer in-flight admission or re-execution safety from this
completed-terminal witness, and do not advertise it in production.

## Same-file pre-admission crash rehearsal

The disposable NRBF/1 format has an exact combined DDL and one cooperative
writer/file lease, one connection and one immediate write transaction. It
does not open or migrate the host-only or journal-only formats. Host Create
registers stable stream eligibility with the session; first lease claim
records that this stream must not be silently re-created if lost.
Close and resource retirement are withheld in this composition.

Only the first valid protocol reservation installs a fresh, bounded
one-use marker. The guarded host requires the live lease, exact original
in-flight Submit and binding, and matching host identity. It commits the
marker consumption and original admission together before dispatch. A
validated recovery seals unused markers and advances the recovery
generation even on the same fence. Renewal alone does not seal. A
definitive Conflict requires a sealed marker and verified absence of the
exact host row under exclusion; ambiguity stays OutcomeUnknown. A
consumed marker cannot create a new reservation or acquire a new cursor
from an absent protocol receipt. Accepted receipts stay pinned in the
bounded combined fixture. An expired negative receipt cannot remint a
fresh marker.

`cargo test --locked -p north-daemon --bin northd pre_admit::` drives the
official dispatcher in two Linux processes on this same file. The first
exits after reservation and before host admission. In the second, a fresh
Observer after exact fixture-clock expiry forces the real guarded callback.
The original invocation reconciles as no start, whereas an independently
authorized fresh invocation with the same message creates one real host
execution and one local SSE POST. The original never adopts that execution.
This does not establish transport restart, provider in-flight replay,
real-time ownership, durable shutdown, authoritative revocation or file
rollback protection. The production server still does not use this mode.

The window after the host has committed but before RAEP Accepted has a
separate transaction-level witness,
`store::bridge::tests::recovery::new_fence_recovers_committed_identity_before_raep_acceptance`.
A new fence can reconcile the original consumed marker to the original
host execution, then settle the corresponding RAEP acceptance once.
An old fence, changed request fingerprint and wrong execution ID cannot
settle it. There is exactly one host receipt and one consumed marker.
This witness does not run an inference or kill a process in that window.

The separate Linux witness `in_flight::accepted_partial_after_exit` starts
a real SDK request and holds the peer TCP connection open after one
UTF-8 SSE fragment, with no final chunk, provider terminator or EOF.
Before process exit it proves the exact four retained frames, host Active,
one matching consumed/accepted identity, and pending cursor `2:6`.
The fresh observer triggers the pinned watch of existing pending work,
not another Submit callback. The original four typed envelopes are
unchanged; the same message is closed and the same execution becomes
indeterminate, with cursor `3:done`, unknown usage and no pending work.
An exact Submit retry returns the original ID without creating another
event or provider request. The parent observes one provider socket total.
This is the post-RAEP-Accepted window only; the pre-Accepted witness above
uses store/journal calls. Neither uses a restarted WebSocket carrier,
production lease timing or an external live provider.
