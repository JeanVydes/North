# Retained behavior results in Memory

Memory is volatile and provides no process recovery. The production daemon
uses explicit retained-result budgets. Plain Memory, SQL, and stores without
retention support reject retained work. Inference submissions cannot request
retained behavior results.

## Production operations

An operation source opts in through `OperationRegistrar::register_retained`
with a `RetentionSpec`. Other operations may continue to use transient
admission. The daemon reserves the requested bytes before work, using the
existing supervisor and store. Its default Memory budgets are 8 MiB and 64
results per owner, and 32 MiB and 128 results globally. Individual requests
are limited to 1 MiB and five minutes. These budgets cover retained payloads,
not the process heap.

The operator may choose these values in the daemon configuration:
```toml
[retention]
max_result_bytes = 1048576
max_ttl_millis = 300000
owner_bytes = 8388608
total_bytes = 33554432
owner_results = 64
total_results = 128
```
These are defaults, not hidden constants: all values must be nonzero,
`owner_bytes <= total_bytes`, `owner_results <= total_results`, and
`max_result_bytes <= owner_bytes`. Changing them applies only to future
admissions; already admitted results keep their original reservation and
policy. The transport/frame payload bound remains a separate protocol limit.

The host binds the versioned JSON codec and the retention policy to the
result contract. RAEP records a reconciliation marker for opted-in operations
and reauthorizes each replay before reading the host result. It does not
store a second result body. The transport checks authority again at handoff.
A replay with missing or expired host evidence never executes the operation.
This mode requires volatile RAEP admission and is rejected with a journal.
That fail-closed boundary is exercised end to end against `PersistentJournal`
by `crates/north-daemon/tests/retained_durable_boundary.rs`, which asserts
`StandardErrorCode::Unsupported` before any handler execution. Durable
retained results remain unsupported by contract.

## Producer and receipt

A host opts into byte budgets per complete owner and per store using
`Memory::with_result_limits`. An embedded behavior selects the output mode
on its usual submission with `Submission::retaining`. Its codec name,
version, encoded-byte reservation and lifetime join the host fingerprint
in receipt equality. Changing any of them conflicts, including when there is
no free behavior permit. Replay returns the existing execution ID without
running the binder, repeating the effect, delivering a receiver or granting
read authority. Ordinary transient delivery is unchanged.

Memory reserves the whole requested size and capacity for both lifecycle
observations before granting Fresh. While work is pending its reservation
does not expire. The worker acquires the sole bounded backing before bind or
effect. The trusted, consuming codec writes once, outside the store lock,
into that buffer, returning the used prefix; no intermediate heap buffer is
required. The full backing, not just the used prefix, remains charged.
These are payload budgets, not bounds on the process heap, caller-owned
typed values, disclosed copies, or the number of receipts.

Terminal success with an available body has one linearization point:
a cancellation request alone cannot undo a normal return already observed
by the worker. As with transient results, known completion can settle from
active or cancelling. The store verifies the expected revision and reservation, then moves the
buffer and publishes the terminal observation together. A definite competing
revision does not consume the buffer. An ambiguous mutation is not retried.
A codec failure after effects cannot confirm what those effects accomplished;
a confirmed no-body terminal keeps that uncertainty and its receipt while
releasing its byte reservation. Neither recovery nor a read reruns work.

## Disclosure and release

The host must authorize the exact store instance, owner, optional session,
execution and codec before minting a `retained_result_reader` with its own
revocation token. The reader cannot admit, cancel or mint grants. Seeing a
receipt or ordinary observation gives no access. Missing, foreign, closed,
wrong-codec and revoked reads disclose no status. An authorized read
distinguishes pending, ready, expired, and the known terminal reason for
unavailability. Ready copies only the initialized prefix. Memory orders the
copy against Close, rechecks elapsed time after copying and checks monotonic
revocation before handoff. A previously lawful disclosure cannot be undone.

For Memory, expiry linearizes at the locked read that copies the initialized
body. An authorized copy already in transit may arrive after its TTL. RAEP
still checks current authority at transport handoff. A new read at or after
expiry cannot obtain the body. Production readers also bind the complete
submission key, fingerprint and retention policy to the stored receipt.
Revoking this capability is not execution cancellation.

Time is measured from successful settlement using the store's monotonic
clock, not a client timestamp or restart-relative deadline. At the boundary
the body is inaccessible; its allocation is reclaimed on a read or the next distinct, eligible retained
admission attempt, even when the existing row cap prevents creating a new receipt.
There is no clock-driven background task. A sessioned producer must also consent to early release
on Close. Close reclaims session-scoped tombstones (which are unreachable
after close) while preserving live execution records and observation history
until bounded closed-session reclamation runs under `MAX_EXECUTIONS` pressure.
Unscoped results are released only by expiry (or dropping Memory).

This slice replaces the local reservation and result-settlement behavior
studied in [#59](https://github.com/JeanVydes/North/pull/59) and
[#54](https://github.com/JeanVydes/North/pull/54). Pre-reserving terminal
observation capacity removes Memory's late quota rejection after effects.
No SQL retention parity, generic post-effect rollback, durable recovery, or
reclamation of all accumulated execution records is established.

For explicit, monotonic generation-based reclamation of terminal receipts,
tombstones, and closed sessions in `Memory`, see
[longitudinal-reclamation.md](longitudinal-reclamation.md).
