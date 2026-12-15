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
composition. Keep topology and agent-loop decisions separate; no real
extensions or definitive loop before the applicable approval.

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
