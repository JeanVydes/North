# Extensibility signatures for review

Status: approved direction for a minimal extraction, with the requirements
below. These signatures are review sketches, not a stable API. Implementation
is reviewed in a separate clean PR on main; no extra crate, wire change or
product extension is part of this decision.
This follows the [accepted direction](extensibility-checkpoint.md).
[#43](https://github.com/JeanVydes/North/pull/43) and
[#45](https://github.com/JeanVydes/North/pull/45) remain test evidence,
not branches to merge into the runtime.

The signatures below describe the first **shape**, not final names or error
enums. `BoxFuture<'a, T>` is shorthand for a bounded asynchronous call,
not a decision to box every future. Prefer concrete generics at known
composition points; erase only at the heterogeneous task queue or existing
RAEP registry when needed.

## 1. One admission and lifecycle

Reuse `Submission`, `Admission`, `ExecutionId`, receipts, `State`,
`Outcome`, `Snapshot` and `Observation` from the existing runtime. This
sketch does not define parallel representations. The host constructs the
effective scope and admission request after checking the caller, contribution
and effect. The contribution supplies the behavior, never
a supervisor, scheduler, administrative handle or ambient runtime context.

```text
// Review sketch. Called by a host adapter, not exported to remote clients.
fn admit_behavior<R, F>(
    &self,
    owner: &Owner,
    request: Submission,
    result: ResultContract<R>, // Provisional, not required if a narrow result port suffices.
    bind_and_run: F,
) -> impl Future<Output = Result<Admission, SupervisionError<E>>> + Send
where
    R: Send + 'static,
    F: FnOnce(ExecutionId, CancelSignal) -> BoxFuture<'static, RunReturn<R>>
        + Send + 'static;
```

- The host creates the intent using the existing submission identity. The
  trusted adapter must domain-separate fingerprints by execution kind, scope
  and effective operation, even when the requester repeats its key. This does
  not change the existing receipt encoding or make an embedded caller that
  invents fingerprints trustworthy. A replay returns the existing reference
  without dispatching or granting fresh ownership.
- The existing `ExecutionId` is the assigned identity. `CancelSignal` is a
  read-only cooperative signal, not a capability to cancel other work. Extra
  capabilities are supplied individually by typed composition, not through
  a bag of services. The submitted callback is a trusted host adapter: it
  binds the already authorized typed handles to the assigned execution before
  entering the contribution's body. The contribution receives the bound handles,
  never the binder or a means to choose an arbitrary scope. The supervisor
  owns and drains admitted work using the same lifecycle. Behavior capacity
  does not borrow an inference slot. If binding fails after admission, settle
  that existing execution through the normal lifecycle without polling the
  body. `Started` records attempt reservation, not proof of an effect. An
  exact retry returns the original receipt and does not bind again.
- Returning a typed result is a proposal for settlement, not an
  authoritative transition. `ResultContract<R>` is provisional and limited
  to the concrete retention/query need. Prefer a small, explicitly bounded
  volatile result path; arbitrary serialization, unlimited bytes or durable
  recovery do not follow from `R: Send`. Do not add a result framework.
- A child relationship applies only to an independently and freshly
  admitted child for which the host granted authority. Cancellation uses
  that scope and does not automatically take ownership of a replay.

## 2. A typed capability is not perpetual permission

```text
// Example of a contribution-owned interface, not a trait supplied by North.
trait EvidenceIndex {
    fn lookup(&self, query: Lookup)
        -> impl Future<Output = Result<Entry, LookupError>> + Send;
    fn watch(&self, after: EntryCursor)
        -> impl Stream<Item = Result<Entry, WatchError>> + Send;
}

fn configure_a<B: EvidenceIndex>(settings: ASettings, b: B) -> A<B>;
```

`B` is an implementation of the contribution's own typed contract, with
operation-specific types, errors and streaming where needed. It can be
replaced in host composition without editing A or North. There is no
universal `Call<I, O>` trait, shared error shape or obligatory invocation
wrapper. Revocable authority is independent of interface shape. A receives
neither the issuer nor a grant store. A held handle binds its contribution, permitted operation,
resource, and the execution for which it was issued. The host intersects
consumer authority, extension authority and per-execution authority; it
checks the current result of that intersection at **each use**. This is
a semantic obligation, not a general policy engine. Revoking the edge
denies future protected uses of the already-issued handle; it does not
implicitly cancel the execution that owns it. Invoking A grants neither
B access nor administrative rights.

For a pure call, the host can order local admission against revocation.
For an external effect, the guarantee is only as strong as the commit
boundary or upstream fence that supports it. A preflight check is
insufficient, and no protocol lock is held across I/O. Keep unproven
asynchronous or stable-key mutation routes unsupported; never claim that
revocation undoes already admitted external effects.

## 3. Observation, result and cancellation are separate

```text
// Each value is issued for an authorized execution or history selection.
impl ScopedObservations {
    fn next(&self, after: Cursor)
        -> impl Future<Output = Result<Option<(Cursor, Observation)>, ReadError>> + Send;
    fn state(&self)
        -> impl Future<Output = Result<State, ReadError>> + Send;
}
impl ScopedResult<R> {
    fn read(&self)
        -> impl Future<Output = Result<ResultAvailability<R>, ReadError>> + Send;
}
impl ScopedCancel {
    fn request(&self)
        -> impl Future<Output = Result<(), SupervisionError<E>>> + Send;
}
```

- `next` should delegate to the existing committed observation reader; it
  uses the runtime cursor, not a RAEP delivery sequence. A scoped read must
  check the current grant and never accept an arbitrary execution ID. A
  waiting read must check it again before releasing data if permission
  could have changed during the wait.
  `state` is authoritative even if no report exists. Result availability
  distinguishes pending, held, absent and expired; it cannot substitute
  for lifecycle state. Cancellation acknowledges a request, not
  termination or reversal of an effect.
- `ScopedHistory` is a documentation boundary only. Do not implement
  or export a general history service during this extraction. A page is bounded and tied to its scope and a canonical
  revision/provenance. Canonical history is not a mandatory conversation.
  The consumer can build a context projection from evidence without
  rewriting the canonical record; initially reuse native Norte SDK
  `ModelRequest`, `StreamEvent` and continuity with the exact binding.

## 4. Composition and transport

Use a constructor such as `configure_a` with validated, explicit host
configuration. Typed Rust wiring does not require hard-coded configuration;
the operator chooses implementations and permissions. Disabled, ambiguous
or missing dependencies fail before the corresponding contribution becomes
available. No automatic privilege by distribution or implied transitive grant.
An ordinary client is not the operator. No registry, dependency solver,
loader, new lifecycle or reload infrastructure is needed for this first cut.

For remote exposure the host installs concrete `OperationHandler` adapters
through existing RAEP `OperationRegistry::register`. The adapter maps a
verified context and concrete request DTO to one scoped capability;
RAEP still owns correlation, dispatch, schemas, attachments and replay.
A client knows A's contract, not its dependencies or host settings.
Mutating operations don't silently fall back to read-only or a check of
an earlier controller lease. A trusted native contribution is not sandboxed.

## What the first extraction actually exposes

[#47](https://github.com/JeanVydes/North/pull/47) exposes an experimental
embedded Rust entry point, not a stable extension API or a new RAEP route.
A fresh admission can deliver one result through a process-local
`oneshot` channel after settlement. That channel is not a retention
store: it supports neither later queries by execution ID, reattachment
or replay of the value, nor recovery through RAEP or after restart.
The former `Copy` restriction has been removed. The 256-byte inline limit
is provisional, not an eventual contract for extension results. Receipts and
canonical lifecycle observations remain independent of result delivery.

An embedded host may instead opt into [local retained results](retained-results.md)
in the Memory profile. Nothing about the original transient receiver changes.

Revoking a capability governs its next protected use. It does not by
itself cancel an execution; cancellation is a separate lifecycle request.

## First consumer: child inference

An external loop needs the SDK's complete response to execute a tool and
continue. Giving it a supervisor would also expose unrelated sessions,
cancellation and observations. Instead, the trusted host uses
the single `admit_behavior` callback. Its borrowed `ParentScope` binds zero
or more independent, non-cloneable `Inference` grants to one parent, owner
and optional session. Each grant is sequential; two grants can run concurrently
within the same inference limit. Only the host sees the binding callback.
Other capabilities are ordinary typed captures, not new admission variants.
The consumer neither assigns North identities nor selects records to read.

`Supervisor::start` needs no model. On every inference the host checks
authority, commits to the exact effective request and scope in `Submission`,
and supplies a `BoundModel`: the actual SDK port with a non-secret deployment
digest. This is not a router. The SDK port exposes its native reference but
not the HTTP profile, so the host must distinguish providers, endpoints,
wires and policy versions, and check history provenance across deployments.
A shared model name is not permission to reuse continuity. North rejects
native tokens unless the selected SDK adapter permits replay unchanged.
On one sequential grant, a changed deployment also rejects all native
continuity tokens, even if it presents the same SDK model identity.
For the first request, independently composed grants, or imported history,
the trusted host must establish deployment provenance. As in the official
agent host, bind each current turn to one actual deployment. Never infer
provenance from the stamped receipt or from an SDK model name.
Transform or remove incompatible material before fingerprinting, never after.

The composed daemon records hashes of native continuity tokens against the
extension and exact deployment in its private instance directory. A keyed
MAC using the daemon credential authenticates the bounded ledger before it
is loaded on restart. The ledger contains no token payloads. Its exclusive
lock permits one daemon writer per instance. A changed credential, damaged
ledger or invalid signature prevents startup; unknown, conflicting or
different-deployment tokens are rejected. Preserve the instance directory
and credential when reopening conversations. The ledger does not provide
rollback protection against a local actor able to replace private instance
files, and it is independent of execution recovery.

For receipt matching, `BoundModel::commitment` computes SHA-256 over
`north:inference:v1`, the fixed 32-byte deployment digest, then the native
provider ID, model ID and original host fingerprint, each prefixed by its
two-byte big-endian byte length. A changed binding conflicts on the original
key, including during saturation. Older unstamped fingerprints do not match.
Pass an unstamped proposal to submit; reproduce the commitment only for
receipt lookup, never dispatch to reconstruct an uncertain result.
[Public consumer coverage](../crates/north-store-memory/tests/supervision/multimodel.rs)
exercises two simultaneous providers and a model-free behavior.

The ordinary admission queue checks the host's revocation signal before
entering store admission. Revoking later does not withdraw authorized work
or cancel the parent. Only a fresh child can deliver the original SDK
`Accumulated`, after successful settlement, permit release and a second
authority check. Replay never grants read access. Cancellation or exit of
the parent signals outstanding child work. The supervisor drains it; a
parent's terminal observation does not prove an external effect stopped.

The single entry point accepts owned results without requiring `Copy`; the
existing 256-byte inline check cannot bound indirect memory. The trusted
host and consumer must bound all content, item counts and error payloads.
A returned computation can contain a typed failure. Check it separately
from parent settlement. There is no retained behavior result or retry.

## Host composition

On Linux, `north_daemon::run` lets a trusted embedding assemble the same
supervisor, gate and WebSocket server as the standard binary. The host
selects the store, SDK binding and operation handlers. Authentication,
principal equality, session membership and shutdown gates still apply.
An additional permission callback only grants operation discovery and
matching session-scoped calls. For controller-protected effects, use
RAEP's non-retryable Invoke path: the pinned dispatcher admits it under
the controller lease immediately before invoking the handler. This does
not extend to stable-key retries or to later external effects. No loop
or operation is installed by default.

## Earlier extraction evidence

[#45 at `50a2001`](https://github.com/JeanVydes/North/commit/50a2001bdca88dd1a9e04a519ddcd7ed33670c9c)
passed targeted and hosted verification. Its same-handle revocation is a
pure local call, its remote host is RAEP's reference runtime, and its
standalone package demonstrates the A/B capability contract, not a complete
independent daemon. Scripted SDK continuity does not establish a general
history contract or a production provider guarantee.
