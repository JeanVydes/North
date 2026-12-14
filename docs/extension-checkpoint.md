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
| Built-in plugin | Official provenance or distribution, never access to private APIs, extra authority, or default activation. |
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
official plugins later; official distribution does not make them core.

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
   configuration for unrelated dependency or responsibility growth. Explain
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
