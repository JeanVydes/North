# Terminology and boundary decisions

## Additional terminology

Not every term needs its own type. Give an entity a distinct identity only when it is correlated, authorized, or retained independently.

| Term | Normative meaning and boundary |
|---|---|
| Runtime / Host / Service / Daemon | The runtime owns execution and its lifecycle. The host authorizes and composes capabilities. A service is a configured instance, not a universal trait. The daemon supervises its process and transports. |
| Adapter | Explicitly translates to and from an external system, including its failures. It neither sets policy nor acquires authority implicitly. |
| Execution / Attempt / Invocation | An execution is admitted work with a single terminal outcome. An attempt is one try within an execution: initially just one, with no automatic retry. An invocation is a correlated operation request with a receipt. It may return immediately or admit an execution. Give each a distinct ID only if it has its own lifecycle or correlation. |
| Admission / Effect | Admission checks and orders preconditions and reserves work. An effect crosses an external boundary and cannot be undone by cancellation. Observing a lease does not establish that an effect occurred. |
| Result / Outcome | A result contains typed, possibly partial operation data. An outcome records how execution ended and whether an effect could have occurred. Neither substitutes for the other. |
| State / Record / Revision | State is canonical and has an owner. A record persists a fact or transition; it is not a SQL format or a socket event. A revision is a concurrency token, not a clock or RAEP position. |
| Resource / Reference | A resource is provided by an owner and obtained only with authorization. A reference identifies a resource or is absent; it never grants access or triggers a fetch. |
| Scope / Principal / Authority / Grant | Scope defines membership. A principal identifies the caller. Authority permits decisions under current policy. A grant is revocable permission from the host, not a descriptor or a fact. |
| Capability / Contract | A capability describes technical support for a mechanism. Always specify whether it belongs to the protocol, SDK or model, or an extension. A contract specifies types, effects, scope, and verifiable invariants. |
| Extension / Plugin | An extension supplies behavior through a public contract. A plugin packages and composes one or more extensions; direct host composition needs no plugin. The foundation does not ship plugins. See the [extension checkpoint](extension-checkpoint.md) for the later boundary. |
| Layer / Strategy | A layer composes behavior through an existing contract without taking authority. A strategy chooses behavior outside the core. |
| Observation / Event | An observation is a bounded, correlatable projection of canonical North state and does not mutate it. An event represents an observation externally or carries a protocol signal; it is not a second source of truth. |
| Interaction | A question and answer correlated with a scope or execution, with expiration, an audience, and one-time settlement. It is not an approval policy. |
| Lease / Fence | A lease defines the lifetime and scope of an assignment. A fence prevents stale owners from making new admissions and must be checked at the point of mutation. RAEP attachment or controller status is not an application fence. |
| Checkpoint / Recovery | A checkpoint is a consistent observable state and cursor under one owner. Recovery reconstructs verified state after failure; it never decides to resume work. |
| Binding | The authorized identity of the effective vendor, wire, service, and model at the relevant revision. A binding is neither an automatic choice nor an ICR registry entry. |

The core does not require a conversation, a RAEP session, or a persistent agent. An explicit application scope can admit isolated inference or operations that do not use inference. The RAEP adapter resolves the principal, scope, North session, and attachment through a validated binding. The domain does not use protocol IDs. This effort introduces no parent-child graph. Each reference must be verified before commit; missing references are rejected, never created implicitly.

## Disposition of the 30 vectors (§10)

| Vector | Boundary and rationale |
|---|---|
| Session | Composition and the RAEP adapter group work through an explicit scope binding. Sessions are not required for every execution or conversation. |
| Agent | A public description of the RAEP service, not a persistent domain entity or policy. |
| Agent loop | A possible future consumer of results and operations, not a prescribed template. |
| Turn | Not applicable: North assigns no owner to turns. Honor upstream discriminants only in the adapter. |
| Fork | A future use of references and authorization, not a type, operation, or UI in this effort. |
| Rewind | A future use of revisions and mutations. Do not edit canonical history. |
| History | The core retains lifecycle, outcome, and authority records. Conversational projections do not belong to the core. |
| Context | Typed SDK input, not selection, compaction, memory, or a dependency on conversations. |
| Job | No separate entity. An identified execution with a lifecycle covers bounded autonomous work. |
| Scheduler | The core owns admission, supervision, bounds, and local fairness, not priority policy or distributed scheduling. |
| Queue | A bounded mechanism within the supervisor or adapter. It makes backpressure explicit and is not a second jobs database. |
| Agent hierarchy | Out of scope. Ownership does not imply a parent relationship. |
| Background work | Supervised execution whose ownership is independent of the connection, not a separate class of work. |
| Attachment | A RAEP protocol primitive. It is not a North scope or authority by itself. |
| Model selection | The host establishes an explicit or ICR-assisted binding. The SDK validates it; autonomous strategy is out of scope. |
| Retry | One initial attempt. Waits and retries require an explicit SDK policy. No automatic resubmission or general retry policy in this effort. |
| Recovery | The core owns state recovery; the protocol adapter owns replay. The consumer decides whether to continue. |
| Approval | A future use of interactions and grants under host authority, not a hard-coded policy or operation. |
| Budget | The host allocates budgets. The core enforces bounds and accounts for usage with explicit units and absence; it does not price or schedule work. |
| Workspace | A generic ownership scope, not a directory or coding-agent concept. |
| Memory | Out of scope: the runtime has no recall, substitution, or conversational memory semantics. |
| Artifact | A resource only when a real use has an owner. No general category or speculative byte store. |
| Command | An operation contract with a concrete exposure path. Some CLI commands legitimately administer the daemon. |
| Tool | The adapter uses the SDK's tool schema and round trip. Authorization and operation primitives are shared where applicable. No automatic tool execution. |
| Action | A typed operation with an effect classification, not parallel private infrastructure. |
| Event | North's observations and their RAEP projection have distinct owners. Commit before delivery. |
| Hook | A future contract only when a real observation or interception point warrants it. No universal callbacks. |
| Layer | Reuse Norte Layer and Continuation for inference and static composition for other demonstrated contracts. No parallel framework. |
| View | A declared, authorized projection independent of the UI. Use RAEP Presentation when available and verified. |
| Plugin | Not applicable: no dynamic loading or installable fixtures. Demonstrate substitution with test consumers. |
