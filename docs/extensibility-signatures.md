# Extensibility signatures for review

Status: design sketch only. No Rust source, crate, feature, public contract,
wire change or product extension is proposed for inclusion by this document.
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

Keep the existing `ExecutionId` and state machine. The host constructs the
effective scope and admission request after checking the caller, the
contribution and the effect. The contribution supplies the behavior, never
a supervisor, scheduler, administrative handle or ambient runtime context.

```text
// Review sketch. Called by a host adapter, not exported to remote clients.
fn admit_behavior<R, F>(
    &self,
    request: ScopedSubmit,
    result: ResultContract<R>,
    run: F,
) -> impl Future<Output = Result<AdmissionReceipt, AdmitError>> + Send
where
    R: Send + 'static,
    F: FnOnce(RunIdentity, CancelSignal) -> BoxFuture<'static, RunReturn<R>>
        + Send + 'static;
```

- `ScopedSubmit` is a host-created intent based on existing submission
  identity. The key/fingerprint binds the execution kind, scope and effective
  operation; inference and a different contribution cannot collide even if
  the requester repeats its own key. A replay returns the existing reference
  without dispatching or granting fresh ownership.
- `RunIdentity` carries the assigned identity. `CancelSignal` is a read-only
  cooperative signal, not a capability to cancel other work. Extra
  capabilities are supplied individually by typed composition, not through
  a bag of services. The submitted callback is a trusted host adapter: it
  binds the already authorized typed handles to the assigned execution before
  entering the contribution's body. The contribution receives the bound handles,
  never the binder or a means to choose an arbitrary scope. The supervisor
  owns and drains admitted work using the same lifecycle. Behavior capacity does not borrow an inference slot.
- Returning a typed result is a proposal for settlement, not an
  authoritative transition. `ResultContract<R>` stands for one host-owned
  bounded retention and representation contract for this result type;
  arbitrary serialization, unlimited bytes or durable recovery do not
  follow from `R: Send`. Do not add a result framework if a narrowly
  scoped volatile port suffices.
- A child relationship applies only to an independently and freshly
  admitted child for which the host granted authority. Cancellation uses
  that scope and does not automatically take ownership of a replay.

## 2. A typed capability is not perpetual permission

```text
trait Call<I, O> {
    fn call(&self, input: I)
        -> impl Future<Output = Result<O, CallError>> + Send;
}

fn configure_a<B: Call<BInput, BOutput>>(settings: ASettings, b: B) -> A<B>;
```

`B` is an implementation of the same contract and is replaceable in host
composition without edits to A or North. A sees neither the issuer nor a
grant store. A held handle binds its contribution, permitted operation,
resource, and the execution for which it was issued. The host intersects
consumer authority, extension authority and per-execution authority; it
checks the current result of that intersection at **each use**. Revoking
the edge must affect the already-issued handle. Invoking A does not grant
B access or administrative rights.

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
        -> impl Future<Output = Result<ExecutionState, ReadError>> + Send;
}
impl ScopedResult<R> {
    fn read(&self)
        -> impl Future<Output = Result<ResultAvailability<R>, ReadError>> + Send;
}
impl ScopedCancel {
    fn request(&self)
        -> impl Future<Output = Result<CancelAcknowledgment, CancelError>> + Send;
}
impl ScopedHistory {
    fn page(&self, after: HistoryCursor, limit: PageLimit)
        -> impl Future<Output = Result<HistoryPage, ReadError>> + Send;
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
- The history sketch states the boundary, not a reason to add a history
  service now. A page is bounded and tied to its scope and a canonical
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

## Extraction gate, not an implementation PR

[#45 at `50a2001`](https://github.com/JeanVydes/North/commit/50a2001bdca88dd1a9e04a519ddcd7ed33670c9c)
passed targeted and hosted verification. Its same-handle revocation is a
pure local call, its remote host is RAEP's reference runtime, and its
standalone package demonstrates the A/B capability contract, not a complete
independent daemon. Scripted SDK continuity does not establish a general
history contract or a production provider guarantee.

If approved, extract only the minimum necessary admission, scoped
observation and call/authority mechanics in a clean follow-up on main,
with reviewable tests. Do not promote `Factory`, `Grants`, `Report`,
`VolatileProbe`, fixed timeouts, lifetime-based capacity or the
last-inference reader as product contracts. Leave general history,
arbitrary durable recovery, extension loading, real extensions and
stable API/ABI for separately justified decisions. Until the review,
keep the runtime unchanged.
