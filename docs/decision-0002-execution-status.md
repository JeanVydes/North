# Decision 0002: querying execution status

Status: implemented in the PR #1 draft and verified as a read-only slice. It does not close W12.
This slice queries a real execution in an open session without introducing
mutations, hooks, plugins, or new policies.

## One owner per boundary

- The runtime owns the snapshot and its lifecycle, revision, and usage types.
  A single query does not justify a registry, protocol, codec dependency,
  or new trait in the runtime.
- The daemon's private composition exposes version `1` of
  `north.execution.status` through RAEP's typed `OperationRegistry`.
  An empty, closed input DTO and a concrete output DTO define the schemas
  that RAEP enforces. The core interprets neither names nor JSON. The
  operation exposes no text, credentials, raw observations, or information
  about other executions.
- RAEP is the only discovery and dispatch boundary. Discover filters by
  scope. Invoke requires Observe on the exact execution ID, and the server
  checks that the resource belongs to the attached session. The host
  revalidates the principal and resource against the authorized context.
  A session ID supplied as an argument is not proof of authority.
- The persistence adapter reads a transactional snapshot scoped by owner,
  scope, execution, and an open parent session. It does not reserve a
  write, consume events, or contact the provider. An execution without a
  parent session is not exposed, even if an embedded consumer can see it.

## Semantics and authority boundary

A successful query returns a snapshot as of the read, not a subscription.
If the session closes before the read, the query is rejected. Closing the
session after the query obtains its snapshot does not withdraw the result.
Repeating the same invocation ID may return an earlier receipt, subject to
RAEP's checks. Use a new invocation ID for a fresh read. These semantics do
not establish fencing for mutating actions or live revocation. This slice
advertises no additional capability and makes no wire changes.

Revisions and counters preserve RAEP's exact integer values. A missing
counter is not zero. The status does not include provider codes, a replay
cursor, or private details about the cause of a failure.

## Required evidence

Use an official peer to verify authorized discovery, a query following
exactly one Submit, agreement between the terminal outcome and snapshot,
and rejection of unexpected arguments and a resource from another session.
Verify that none of this sends a second request to the provider. Also verify
owner isolation, behavior after session closure, and the absence of writes
locally. A typed embedded fixture confirms that Serde is not required.
This slice does not establish heterogeneous product operations, live
revocation, protected interactions, discovery outside the local daemon,
or recovery.
