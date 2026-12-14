# Extension boundary research

This is a candidate inventory against North c648b7b, not an accepted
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
