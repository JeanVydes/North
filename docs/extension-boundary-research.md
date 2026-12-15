# Extension boundary research

This candidate inventory is not an accepted
extension API, loader, ABI or permission policy. No code or extension is
authorized by this note.

| Surface | North must own | Candidate input or output of an extension |
| --- | --- | --- |
| History and execution reads | Authoritative state, scoping, bounds and revocation | Authorized projections and observation through narrow read capabilities |
| Inference and tools | Binding, budget, admission, lifecycle and effect authorization | Typed proposals to select or transform, reusable SDK inputs and tool declarations |
| Operations | Host grants and admission; RAEP registry owns dispatch and schemas | Typed operation declarations and handlers; no private registry |
| Interactions | Ownership, revocation and protection against stale controller responses | Requests and typed response handling; no authority claim from the extension |
| Extension state and strategies | Scope, quotas, retention and lifecycle guarantees | Extension-owned data and strategies through the minimum capability they need |

The current reader exposes execution observations, not a canonical
history or general store. Do not grant access to the entire supervisor
or introduce a universal context. A store revision CAS does not also
fence external effects or commit arbitrary extension state. Likewise,
Norte's continuation is reusable and can return synthetic output; neither
a layer nor a valid synthetic response authorizes provider I/O.

Evaluate typed Rust composition, trusted native loading and separate
process isolation as distinct options. Typed composition needs no
cross-binary ABI; native loading is not isolation; process isolation
needs enforceable resource and permission controls. These choices are
independent of who authors, packages, installs or activates an
extension. No loader, compatibility mechanism or placement has been
selected. Record only the primitive a real consumer demonstrates is missing.

After the contract and Plugin API checkpoint, use a synthetic external
consumer to exercise an unanticipated contribution, heterogeneous
operations, read/export scope, revocation, controller turnover,
cancellation and no duplicate sends, without changes to North, RAEP or
the CLI. Compare an empty distribution and equivalent official/external
composition. The ownership decision below does not authorize a particular loop,
distribution topology or product extension.

## Accepted: the consumer owns the flow

| Responsibility | Consumer | North |
| --- | --- | --- |
| Logical workflow | Decide whether to stop, branch or request another step. Choose context, tool strategy and orchestration. | Admit each request independently. Enforce the exact authority, scope and limits required by its effects. Never infer permission from a prior step. |
| Admitted execution | Observe progress and request cancellation. | Supervise, persist, settle and recover work within the selected store's guarantees. Enforce scoped observation and cancellation. |
| Recovery | Restore the logical plan and reconcile prior receipts before deciding what to do next. | Preserve execution identity and report uncertainty. Do not rerun an indeterminate effect or reconstruct the consumer's plan. |

These are ownership rules, not claims of complete implementation. North does
not provide a built-in `AgentLoop` or `WorkflowEngine`. In the [embedded
consumer test](../crates/north-store-memory/tests/supervision.rs), the same
model reports `Length` in both cases. Reusing the original receipt causes
no second inference. Only an explicit new submission after settlement
starts a second execution. Its own `Length` does not trigger a third call.

A terminal observation is not a reservation for the next request.
[Settlement](../crates/north-runtime/src/supervisor/execution.rs) commits
and notifies readers before the [dispatcher](../crates/north-runtime/src/supervisor/dispatcher.rs)
drops the worker's capacity permit. A new submission may still encounter
backpressure. The continuation test uses two slots; it does not prove
immediate readmission with one slot.

**Next decision, still open:** Which externally defined behaviors can North
compose, supervise and expose remotely without changing its core?
`Supervisor::start` accepts a Norte model and a store; `submit` admits
model requests, not arbitrary consumer code. The [daemon](../crates/north-daemon/src/wire.rs)
composes RAEP handlers privately and ships an empty registry. The read
fixture proves dispatch, not general job supervision or a public remote
composition point. Resolve this boundary separately before selecting any
extension API.

## Experimental operation checkpoint

**Decision at `c273f506`: retain the existing RAEP registry and the
[#27](https://github.com/JeanVydes/North/pull/27) read fixture.** Do not
add a North catalog, invocation wrapper or schema validator. The host owns
grants and admission; RAEP owns wire dispatch. The [acceptance commands](acceptance.md#open-protocol-and-operation-evidence)
separate the fixture from the empty product configuration.

[#36](https://github.com/JeanVydes/North/pull/36) is review evidence only.
[Verify passed on `f88d46d`](https://github.com/JeanVydes/North/actions/runs/49429324304).
The consumer handles catalog reordering by checking exact identity, extension
scope, session resource kind, requirements, mode, effect, idempotency and
both schemas. It already knows the Rust types. Structural equality does not
establish semantic compatibility or bind a string ID to those types at
compile time. Do not merge this duplicate check or make it an acceptance gate.

At RAEP `b086a9b`, typed registration regenerates the two schemas that
`OperationSpec::descriptor` already requires. The fixture derives them
from the actual types. New `InvokeRequest` inputs and returned values use
dynamic wire fields; `recover_invocation` handles an unanswered request,
not a new call. Do not turn fixture encoding into a product codec. Require
a bounded typed handoff at the protocol boundary and preserve direct Rust
calls without Serde. Neither path grants authority.

### Independent review before stabilization

Apply [A4 and A5](../ARCHITECTURE.md) and [W10, W12 and W21](acceptance.md)
to one combined revision. Reuse the existing binding and lifecycle:

- Verify hidden contracts are omitted and direct calls with a wrong resource,
  unsupported version, invalid input, missing or revoked grant never reach
  a handler. Prove typed embedded use and compile-time input rejection.
- Keep protected writes unavailable until the host can order admission
  against revocation, takeover, detach, expiry and fence loss. Bind the
  exact controller, principal, scope, resource, contract, interaction and
  invocation. Test both sides of admission: zero effects before a denied
  admission; retain the receipt and reconcile an admitted action without
  repeating its effect. No protocol lock spans external I/O.
- Check scoped observation, cancellation and shutdown under the same
  lifecycle. A missing observer cannot prevent settlement. A refusal for
  a nonexistent interaction is not proof of protected approval.

Record results and unresolved assumptions separately. No stable API, ABI,
loader, real extension or repository layout is approved. An official
extension must be removable, build externally against the same public
contracts as a third party and run without a North edit, privileged access
or implicit activation. Keep the minimal distribution empty.
