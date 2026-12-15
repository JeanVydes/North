# Extensibility contract checkpoint

Status: accepted direction for the first experimental contract. The gates
below authorize bounded experimental witnesses, not a stable API, an ABI or
loader, production activation, or real extensions.
North main baseline: `f5b1c82`. The earlier [boundary inventory](extension-boundary-research.md)
and [supervision boundary](decision-0008-supervision-boundary.md) still apply.

## Accepted direction

North owns the lifecycle and authorization of admitted work; the consumer
owns the behavior and its flow. Review a small, typed embedding contract first,
not a new plugin framework. Start with explicit Rust composition at the host,
using capabilities granted per contribution. Keep native code in a trusted
process; process isolation and dynamically loaded plugins are separate choices.

| Capability | North or upstream owns | A consumer may do |
| --- | --- | --- |
| Admitted work | North owns ID, limits, admission, cancellation, observation, settlement and orderly drain. The selected adapter defines durability. | Define the behavior; submit a scoped request; hold a scoped execution reference. Set the logic for continuation, retry, stopping and orchestration. |
| Inference | Norte SDK owns typed request, binding, stream events and assembly. North checks the effective binding, budget and permission; ICR contributes evidence, not a grant. | Submit a permitted native request and consume committed typed observations. A tool call observed in a stream is data, not authorization to execute it. |
| History and context | North owns canonical facts and their scope. Canonical history is committed domain evidence, not a mandatory conversation, transcript, message-role schema, or model input. | Read explicit, authorized, bounded views. The consumer selects and composes a typed projection with source revision/cursor and provenance; never rewrite history for pruning, compaction or recall. |
| Tools and operations | Reuse Norte tool types where suitable and RAEP's typed registry for remote operation dispatch. The host checks authority at the effect boundary. | Declare a typed operation or tool, receive only its required invocation capability, and decide whether to request an effect. No credentials or arbitrary store access. |
| State and results | North owns execution results and observation boundaries, not arbitrary strategy state or its recovery. | Produce typed bounded results. Retain workflow checkpoints only through a separately justified scoped contract or consumer-owned storage; do not extend Store to a universal key-value API. |
| Interactions and representations | Pending interaction identity, audience, expiry, single resolution and authority belong to the host. A representation is a projection, not state or authorization. | Describe typed input/output or request an interaction. No renderer, approval engine, UI-specific operation or implicit permission. |

Do not export a larger `Supervisor`, universal context, router, plugin-specific
manager or second scheduler. Reuse existing small interfaces first:
`ObservationReader::next` is a reader over committed native observations;
submission, read and cancellation are separate capabilities, not one ambient
handle. Separate behavior capacity from inference capacity; semantics may
include backpressure and consumer-controlled retry, not an automatic loop.
Only a freshly admitted child may be owned by its parent. Replay or receipt
lookup must not grant new observation, cancellation or execution authority.
Preserve receipts and indeterminate outcomes under uncertainty; do not
promise exactly-once external effects.

## Composition, communication and authority

- In-process consumers use ordinary typed Rust calls with explicit dependency
  injection; no Serde or dynamic JSON in domain contracts. Capabilities are
  directional, scoped and passed only to the component that needs them.
  The host selects implementations and declares dependencies before serving.
  A conforming replacement must be selectable without editing the consumer
  or North. Typed Rust composition is how implementations are wired, not a
  restriction on where configuration values originate.
- For remote operations, register each typed `OperationHandler` once in RAEP's
  existing `OperationRegistry`. Use its contract identity and version,
  schema generation, scope and dispatch. Don't create a North registry,
  duplicate catalog, second wire or product-specific client decoder.
  Tools, operations, observations and interactions are not interchangeable.
- Consumers compose via an explicitly supplied typed capability or a named
  authorized RAEP operation. Prefer this to a global event bus, runtime
  lookups or implicit dependencies. Fail composition on ambiguous identities
  or cycles. No hidden priority or discovery-order overrides. Add an ordering
  contract only for a demonstrated ordered composition.
- Keep installation, activation and permission separate. An administrator
  can supply validated configuration at deployment or through a separately
  authorized control surface; neither compile-time-only configuration nor
  hot reload is required. Validate one composition before exposing it. A
  contribution that is disabled must not register an active handler. No
  change in author, package or location broadens access. Configuration and
  public descriptors are not grants.
- Keep administration separate from consumption. A centrally hosted North
  instance may expose execution and observation to ordinary agent clients
  without letting them configure the host, select trusted code, alter
  grants, or activate components. Administrative authority belongs to a
  separately authorized host/operator, not a broader interpretation of
  controller or discovery scope. No new admin endpoint or multi-tenancy
  is part of this checkpoint.
- Distinguish the consumer grant (the authenticated requester may invoke
  or observe a specific resource), the extension grant (a contribution
  is allowed to request a capability under the host's policy), and the
  execution grant (authority for this particular admitted action and
  resource). The effective execution authority is no broader than the
  intersection of the applicable grants and conditions. Invoking A grants
  neither the consumer nor A implicit B authority. B does not lend its
  permissions to A. A granted handle is not perpetual power: revalidate
  the current scoped grant at each protected use, even when the consumer
  already holds the handle.
- Check current principal, target resource, scope and effective grant before
  disclosure or effect, including after reconnect. Order protected admission
  against revocation and controller changes using proven fences, not a prior
  read of a lease. RAEP at the current pin guards only applicable
  non-retryable `Invoke` at logical admission; it is not a durable fence
  for stable-key writes or `Submit`. Don't advertise the unsupported path.
  Don't hold protocol locks over I/O. Revocation need not erase legitimate
  previously admitted work; resolve that by contract, not by pretending
  external effects can be undone.
- In-process native code is trusted, not sandboxed. Capability interfaces
  constrain what North grants through its API; they cannot restrict arbitrary
  OS access by a trusted binary. Evaluate separately isolated processes only
  when a real consumer needs a stronger boundary. RAEP alone isn't a sandbox.

The released Norte SDK supplies layers and continuations; do not implement an
alternative middleware. [Current constraints](norte-sdk-reuse.md) remain:
`LayerContext` requires a real session/turn and continuations may be reused.
Neither a synthesized context nor reusing a continuation grants a new send.
Keep tool schema and erased upstream payloads at their existing boundaries,
without adding a second tool executor as part of this decision.

## Official extensions and distribution

Use **official extension** for provenance, **bundled** for packaging, and
**active** for an operator's explicit composition. None implies authority.
The minimal North distribution is empty. A separately assembled bundle
may package official extensions without activating them. North must not
depend on a concrete extension; official and third-party consumers must
use the same public contracts.

| Repository arrangement | Benefit | Risk or condition |
| --- | --- | --- |
| Same repository and workspace | Cheapest coordinated builds and tests. | Hidden private dependencies and shared release assumptions; require an external-build gate. |
| Same repository, separate workspaces | Shared review with explicit dependency graph separation. | Parallel workspace tooling and release maintenance; location still gives no privileges. |
| One independent official-extension repository | Clear ownership; one coordination point for a curated bundle. | Pin public North versions and test independently across releases. |
| One repository per extension | Independent owners and cadence. | More version coordination, tooling and CI overhead. |
| Hybrid | Separates genuinely different ownership or cadence. | Justify each additional repository, rather than designing a topology in advance. |

Accepted future direction: once a real official distribution is needed,
use an independent official-extension repository. Its creation, packaging
and release are not authorized by this checkpoint. Keep test-only
external consumers as fixtures. Prove that an official consumer can be moved
outside the source tree and compiled against public contracts without a
North edit, private dependency, reserved identity, default activation,
special dispatch, permission exception or lifecycle exception. Independent
release cadence and version pins are distribution policy, not a runtime ABI.

## Evidence and gates

[#42](https://github.com/JeanVydes/North/pull/42) is a read-only external
daemon-composition experiment. It is not a family of registration APIs.
[#43 at `47fc8f5`](https://github.com/JeanVydes/North/commit/47fc8f545714dcb92dbeb6e4a18a906a363fc671)
proves one supervisor can own a caller-defined volatile behavior with
independent admission, typed observations, retained results and cancellation.
The socket test uses RAEP's reference host on loopback, not production daemon
activation. A new authorized client read the running/completed result after a
clean socket close; another authenticated principal was forbidden before
dispatch. It proves neither complete permissions coverage nor process recovery.
Keep these experiments as evidence. Do not promote their probe result type,
marker trait, limits, fixed timeout, shared receipt namespace or last-only
inference reader into public contracts. In particular, a missing report is not evidence that
an execution is still running. Project the authoritative state independently
of whether a result exists; the fixture's string prefix is not a resource
binding. No design decision should depend on those shortcuts.

After the design decision, require the smallest external typed consumer:

1. Compose without private imports, privileges or a North/RAEP/CLI edit;
   verify an empty composition and failure on a conflicting contribution.
   Show host configuration can select a different conforming capability
   implementation without any source change in its consumer or in North.
2. Compose two test consumers: A receives only an explicitly granted typed
   capability of B. Expose A through RAEP without the client knowing B.
   Disable B and reject activation of A. First use a granted B capability,
   then revoke that specific grant and demonstrate that the same previously
   delivered handle denies its next use, even as the client can still invoke
   A. Test denial of administrative authority separately from ordinary
   consumption. No transitive supervisor access or implicit grants.
3. Let A compose a second inference from authorized typed content of the
   first and maintain continuity for the same binding. Read the retained
   result; prove no duplicate admission on reconnect, truthful terminal
   state even without a result, and no unrelated cancellation.
4. Apply the same contract to an ordinary external build. Keep producers and
   observers bounded, and document terminal retention and explicit saturation
   before any broad activation. The prototype's lifetime cap is not that policy.

Stop after the four gates and review the actual contracts before exposing
a stable API or implementing extensions. If the witness needs broad runtime
access or duplicates lifecycle machinery, report the failed boundary instead
of expanding the supervisor. Transport, storage, and authority
continue to be owned by their existing boundaries.

Open decisions for a later justified slice: live streaming and multiple
owned inference handles, typed cross-process version compatibility, explicit
retirement/retention policy, durable recovery of arbitrary behavior, native
loading or isolation, and release manifests. No product extensions,
new repositories, workflow engine, extra clients or stable ABI are included.
