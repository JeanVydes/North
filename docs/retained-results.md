# Retained behavior results

Retention is a choice of the trusted embedding host. The host sets the exact
versioned result encoding, nonzero whole-millisecond TTL, and nonzero encoded
byte maximum on the submission. All three are part of the immutable admission
receipt. A replay with the same owner, scope, session, key, fingerprint and
policy returns the original execution; a changed policy conflicts. Generation
submissions do not accept an application result policy.

A fresh opted-in behavior reserves capacity in the same mutation that admits
the execution. Each adapter defines its supported policy and quotas. Memory
accepts an encoded maximum through 16 KiB; sealed relational v5 has one implicit
exact maximum of 16 KiB in its existing format. Neither adapter accepts a TTL
above 86,400,000 whole milliseconds. Both reserve fixed slots with quotas of
64 per canonical owner (principal and scope) and 128 per store. Multiple
sessions do not enlarge a quota. These limits are not fairness guarantees.
Other adapters are not required to adopt them. Receipt lookup precedes these
checks; a fresh policy incompatible with the backend is refused before binding
or dispatch. V5 does not reinterpret its historical maximum or change its
on-disk format.

The trusted binder can obtain one result writer for the admitted policy. It
stages typed, consumer-encoded bytes; it does not settle the execution. The
trusted encoder must enforce the writer's budget before materializing bytes.
For JSON, use the published Norte SDK bounded encoder with that budget. A
fixed-width encoder can establish the bound from its type and check it before
constructing the boxed array. Checking a caller-owned box cannot bound the
allocation that already happened, nor claim an overall heap bound. Staging and
settlement both verify encoded length and encoding identity. The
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
