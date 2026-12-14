# Supervision owns work, not the runtime facade

**Status:** audit and proposed boundary. Baseline: North `1f9aa94`,
portable supervisor `7a8326c`. This document does not change public APIs,
close acceptance gates, or authorize a durable recovery mechanism. It
preserves the existing embedding API from [Decision 0007](decision-0007-sdk-native-supervision.md)
while specifying how future changes should narrow it.

## What the code does today

| Component | Legitimate ownership | Coupling to remove or contain |
| --- | --- | --- |
| `Supervisor<S>` | Start and drain supervised work, bound admission, and request cancellation of admitted work. A caller can submit and read committed observations without owning tasks. | Eight public async methods, four of them `create`, `exists`, `close`, and `belongs_to_session`. These delegate session work to storage rather than implement a session model, but they already make the handle a convenient session facade. |
| `Shared<S>` | Private coordination of one owner and active-work domain. Active cancellation tokens, admission capacity, and progress notification belong to that domain. | It also carries the store and one model reference, and exposes a generic blocking access helper to child modules. Do not turn it into a registry of dependencies. Only callers with an identified storage operation should use a bounded storage capability. Do not add policy or configuration to it. |
| `Store` | Atomic admission and receipts, revision-checked changes, consistent observations, bounded pending work. | It also owns four session operations. A session operation can share the durable adapter without appearing on the execution supervisor. Do not split across a transaction: admission and close still need to check session membership and pending work atomically. |
| `dispatcher` | Own the bounded ingress, lease handoff, active worker registration, and drain; persist admission before a fresh dispatch. | Submit currently checks a fixed `ModelRef` and limits; that is a guard, not binding resolution or authorization. The storage-on-saturation receipt path and the fresh route must use the same exact request identity. Result collection keeps at most one cause for the supervisor; that is not an execution diagnostic ledger. |
| RAEP host | Authenticate the connection, apply its grant and scope rules, and project execution state. | `wire/host.rs` holds the full concrete supervisor. Its observation implementation only needs the next committed observation; session consumers should not receive submission, cancellation, or shutdown authority. |

`start` reconciles pending work before dispatch. Scheduling recovery under
exclusive ownership is legitimate coordination. The storage/host boundary
must establish that ownership; a matching owner identifier and a store
clone are not a lease. There must be no second writer while startup recovery
or drain can still mutate that scope, including when an async caller drops
a pending blocking operation. Binding resolution, credentials, policy,
resource storage, and session administration are not supervision concerns.

## What to keep public

Supervision is an internal responsibility. Keep the current embedding entry
point while real callers need it, but do not stabilize or expand the
concrete `Supervisor` as a universal facade. Do not add a `Runtime` object
that merely forwards to it. Expose the smallest useful capability to a
consumer: the observer can read the next committed event; the submitter
can submit; only composition owns startup and drain. Ordinary session work
uses the four existing session methods on the backing store through a
narrow adapter boundary, not a new manager. No separate session trait is
implemented in this cut. Use a small trait or an existing concrete generic dependency
only where it prevents unwanted access or supplies real substitutability.
Prefer compile-time restrictions over convention.

Keep one authoritative lifecycle and one admission/settlement path. A later
resolver can select among bindings before submission, without a supervisor
per model, provider, session, or operation. Do not implement routing now.
Keep bounded task dispatch and blocking-store progress distinct from
observer fanout. A saturation policy must leave room for admitted work to
settle, and dropping a caller must not release the bound on a blocking
operation that is still running.

## What Norte Code demonstrates

At Norte Code `292991c9bad0a40e25b55599653e2a97610b865a`,
[`Service`](https://github.com/JeanVydes/NorteCode/blob/292991c9bad0a40e25b55599653e2a97610b865a/norte-code-agent/src/service/mod.rs#L136)
holds storage, blob and model factories, configuration, planning, sessions,
jobs, approvals, MCP, tooling, and turn coordination. Its sibling modules
add public entry points for configuration reload, MCP activation, plugin
tools and catalogs, job policy, and session listing. Delegation ports and
subagent update consumers still receive `Arc<Service>`. Splitting Rust
files and adding narrow ports did not, by themselves, narrow the shared
object or remove transversal access. North must prevent that dependency
and method growth, not reproduce it under a different name.

## Review gates for the next cuts

1. Inventory the exact caller, authority, and atomicity requirement for each
   method moved or dependency added. Verify the proposed consumer cannot
   call unrelated capabilities. Session operations must still share the
   persistence invariants with admission and close.
2. Run the same generation request, events, and failure schedule against
   Memory and SQLite as additional evidence. Preserve the binary/SSE tests,
   including the opt-in ICR path (`python3 tests/first_inference.py --icr`). Cover no
   dispatch before durable admission, scoped replay, cancellation, and
   correct settlement when observers are saturated.
3. Test exclusive recovery against a competing start and keep lease and
   task ownership through drain. A crash-window fixture is not evidence
   that a production adapter has exclusive recovery authority.
4. Require independent architecture review of every material expansion
   of the supervisor or its private shared dependencies. Reject changes
   that require unrelated consumers to obtain the whole handle.

## First executable cut: observation

Composition supplies RAEP with a concrete observation adapter holding only
an `ObservationReader` and the disclosure owner. The adapter no longer
holds the host or the submission and cancellation handle. The reader uses
the existing observation loop and owner check; delivery positions, admission,
worker ownership, and session transactions are unchanged. A compile-fail
example exercises the absence of cancellation authority on the reader.
