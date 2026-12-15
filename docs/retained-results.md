# Retained behavior results

Retention is a choice of the trusted embedding host. The host sets the exact
versioned result encoding and a TTL from 1 through 86,400,000 whole
milliseconds on the submission. These are part of the immutable admission
receipt. A replay with the same owner, scope, session, key, fingerprint and
policy returns the original execution; a changed policy conflicts. Generation
submissions do not accept an application result policy.

A fresh opted-in behavior reserves one 16 KiB slot in the same mutation that
admits the execution. There are at most 64 slots per canonical owner
(principal and scope), and 128 per store. Multiple sessions do not increase
the owner's allowance. These are ceilings, not fairness guarantees. The store
checks an exact replay before capacity, and refuses a fresh reservation before
binding or dispatch when the limit is reached.

The trusted binder can obtain one result writer for the admitted policy. It
stages typed, consumer-encoded bytes; it does not settle the execution. The
store atomically promotes the reserved result with successful terminal
settlement and its existing terminal observation. A completed behavior must
supply its requested result. Cancellation, failed or indeterminate settlement,
and recovery release unused reservations in the same transition. An active
reservation has no timeout. An ambiguous persistence failure is not evidence
that a write did not commit, and never authorizes another execution.

The backend derives expiration from trusted UTC milliseconds while holding
settlement authority. Admission and reads do not accept caller time. Reads
respect the upper bound at the expiry instant; observed expiry survives clock
rollback. A clock sample below the observed floor cannot justify a new
disclosure. The floor is based on trusted observations, not on future expiry
timestamps. Bounded reclamation discards expired bytes only, preserving the
execution, receipt and expired status. Memory retains these guarantees only
within its instance; it is not restart-durable.

The scoped retained reader is distinct from the transient local channel.
It checks revocation before and after reading and can disclose only the
designated execution in its exact owner and open session. Closing a session
denies further reads without deleting retained data or releasing a live slot.
A transport disconnect does not revoke the host's grant by itself; a new
transport attachment must be authorized independently. North installs no
result retrieval operation by default. The reader is not admission,
cancellation, controller, or observation authority.
