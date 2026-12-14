# Extension architecture checkpoint

Status: **defined; not reached**. This is a roadmap requirement, not an
approval of a Plugin API, packaging format, ABI, loading model, or agent loop.

## Vocabulary to validate

| Term | Working definition |
|---|---|
| Core | Mechanisms and invariants: authorized admission, inference and execution, lifecycle, cancellation, persistence contracts, and observation. |
| Extension | A capability or behavior supplied through North's public contracts. A Rust application may compose one directly without packaging or dynamic loading. |
| Extension API | Public contracts through which consumers supply behavior. |
| Plugin | A possible means of packaging, installing, loading, and composing one or more extensions, potentially of different kinds. |
| Plugin API | Contracts needed to discover and compose packaged extensions. The term does not settle how installation or loading works. |
| Official extension (working term) | A statement of provenance only. It says nothing about packaging, distribution, integration, or authority. |
| Host composition | The application binds implementations and enforces authorization at the appropriate boundary. The embeddable runtime does not own product composition. |

Validate the distinction against actual call sites and consumers. It does
not imply new crates, distinct registries, separate dispatchers, parallel
contract families, or traits without demonstrated need. Reuse the existing
Norte SDK and RAEP contracts where they supply the required semantics.

## Empty by default

North must start and execute its foundation without any installed or enabled
behavior extensions. Official and external plugins use the same public
contracts and authorization. Availability, bundling, and installation do not
enable a plugin. Extensions own their typed configuration; do not put
extension-specific fields in host configuration, introduce a universal
configuration registry, or grant access to the whole supervisor.

No real compaction, recall, memory, planning, multiagent, delegation, MCP,
skills, shell, edit, browser, automatic retry or fallback, or default agent
loop in this phase. Synthetic implementations remain test fixtures, never
installed product features. Compaction and similar policies may become
official extensions later; official provenance does not make them core.

## Required sequence and approval

1. Continue the foundation: supervision, storage, authority, inference,
   RAEP, and generic operations. The future pause does not block this work.
2. Specify justified extension and packaging contracts and prove them with
   separate fixtures. Do not start production plugins to make the contracts
   appear necessary. Once both sets of contracts are available, **pause new
   functionality** while the architecture is audited.
3. Audit each contract for ownership, missing primitives, needless or narrow
   abstractions, excess authority, duplication, and unnecessary constraints
   on future strategies. Check Supervisor, Store, dispatcher, and
   configuration for unrelated dependency or responsibility growth. Include
   the distribution and extraction study below. Explain
   which SDK and RAEP contracts are reused and why. Show that several kinds
   of contributions, including a capability not used to design the
   contracts, work without feature-specific changes to core or CLI. Test
   operations, tools, observation, policies, and strategies against public
   boundaries and grants; registering a callback is insufficient.
4. Obtain independent Astra review. Record the exact candidate, reproducible
   fixture evidence, code references, alternatives, trade-offs, and open
   decisions. Present the report to Jean. Do not begin implementing real
   plugins until Jean and the project agree on the resulting boundaries.
5. Independently investigate agent-loop ownership once the extension
   contracts are available. Do not implement a definitive loop without
   the study and Jean's explicit approval. Choosing a strategy is a separate
   decision from enabling real plugins.

## Organization, distribution, and provenance study

Treat provenance (who maintains or endorses a capability), packaging (its
artifact format), distribution (how it is supplied), installation (whether
it is present locally), activation (whether explicitly enabled), composition
(how a host wires it), and authority (which effects are permitted) as
independent dimensions. Repository or workspace membership changes none of
the last three. Use *official extension* provisionally for provenance.
Compare it with *built-in plugin*, *official plugin*, and *bundled extension*;
bundling is a distribution fact, not evidence of provenance or integration.

Compare these topologies without selecting or creating one:

| Topology | Trade-off to investigate |
|---|---|
| Same repository and workspace | Coordinated development and tests versus accidental coupling to core. |
| Same repository, independent workspaces | Coordinated source history and independent graphs versus maintenance complexity. |
| Separate official extensions repository | Explicit ownership and dependency boundary versus version coordination. Study this option first; it is not selected. |
| One repository per extension | Independent development and publication versus operational fragmentation. |
| Justified hybrid | Match different distribution and compatibility needs without introducing hidden privilege tiers. |

Compare real requirements for compatibility, release and publication
cadence, packaging, composition, testing, and version coordination. Evaluate
a minimal distribution with zero extensions even if a separate distribution
packages official extensions. Bundling never implies installation or
activation. North must not depend on a concrete extension, including
through dependency cycles: extensions depend on North, not the reverse.

### Acceptance: extract without changing North

Use a synthetic official extension until real extensions are approved.
Build it independently outside the repository and workspace against the
same unmodified North revision and public contracts a third party can
use. Compose and invoke the external artifact with no North source or
manifest edits, private dependency edges, or checkout-specific paths.
Repeat the contract witnesses for both origins, with identical input,
grants, and limits. Verify explicit activation, authorized effects,
denials and revocation, lifecycle and settlement, and the same storage
contracts. Verify the minimal instance starts and works without the artifact.
Record exact revisions, dependency graphs, reproducible commands, and
failures, including any internal facilities the consumer could not avoid.

Reject private APIs or contracts unavailable to third parties, dependency
cycles, special handling in the loader or dispatcher, identifiers reserved
for convenience, extension-specific core configuration, implicit activation,
and exceptions to authorization, lifecycle, or storage. Build conveniences
must not turn into architectural privileges. A failed extraction is a gap
in the public API or composition model, not grounds for an exception.
Keep this witness in the acceptance plan for future official extensions.
Jean must explicitly approve the organization and distribution decision
before it is implemented. Do not create additional repositories or real
extensions for this study.

## Agent-loop study brief

Compare a core-owned loop, a loop fully implemented by extensions, and
authoritative core primitives with externally composed strategies. None is
the default or accepted outcome. Separate inference, execution, admission,
tool invocation, continuation, context construction, state transitions,
scheduling, termination, error handling, interaction, authorization, and
strategy. Identify which duties enforce invariants and which select
behavior. Evaluate each option for ReAct, deterministic workflows,
planning, parallel execution, persistent agents, and alternative
strategies. No architecture may imply an automatic tool effect, fallback,
or retry without authorized admission and settlement.

## Traceability

| Supplemental mandate | Enforcement or evidence |
|---|---|
| §1: extension, plugin, core, API, and composition semantics | Working definitions and call-site audit; no structure implied by names. |
| §2: empty by default and equal authority | Empty-start witness, fixture-only inventory, explicit activation, equal public contracts and deny-path tests. |
| §3: loop ownership pending | Independent alternatives study and separate explicit approval. |
| §4: mandatory architecture pause | Public fixture evidence, review report, and explicit approval before real plugins. |
| §5: typed, extension-owned configuration | Review host composition, dependencies, configuration ownership, and least authority. |
| §6: continue the foundation in English | Engineering policy, roadmap, and acceptance ledger; no premature production implementation. |
| Organization supplement: provenance, topology, and extraction | Compare all five topologies and the terminology; verify independent public composition, the empty minimal distribution, absence of privileges, and explicit approval before execution. |
