# Retained behavior results in embedded Memory

This contract is for a trusted Rust host, not an operation on the daemon or
a promise of process recovery. Memory is volatile. Plain Memory, the stock
daemon, SQL, and a Store that has not opted in do not accept retained work.
An inference submission cannot request a retained behavior result.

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
Revoking this capability is not execution cancellation.

Time is measured from successful settlement using the store's monotonic
clock, not a client timestamp or restart-relative deadline. At the boundary
the body is inaccessible; its allocation is reclaimed on a read or the next distinct, eligible retained
admission attempt, even when the existing row cap prevents creating a new receipt.
There is no clock-driven background task. A sessioned producer must also consent to early release
on Close. Close does not reclaim execution identity, receipt, or observation
history. Unscoped results are released only by expiry (or dropping Memory).

This slice replaces the local reservation and result-settlement behavior
studied in [#59](https://github.com/JeanVydes/North/pull/59) and
[#54](https://github.com/JeanVydes/North/pull/54). Pre-reserving terminal
observation capacity removes Memory's late quota rejection after effects.
No SQL parity, generic post-effect rollback, remote result delivery, durable
recovery, or reclamation of accumulated execution records is established.
