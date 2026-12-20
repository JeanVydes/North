# Mandate traceability

The three original documents below are preserved verbatim as historical source material. This matrix maps each source section to North's English operational architecture, engineering policy, and acceptance gates. Obligations within each section are cumulative, not reduced to the title or to a single test. Every row points to an A section in [the architecture](../ARCHITECTURE.md) or to [AGENTS.md](../AGENTS.md), and to a W gate in the [acceptance ledger](acceptance.md). A design classification does not establish implementation or verification. Later sources take precedence only where requirements actually conflict; the original record remains intact. When two rules imply different enforcement mechanisms, review both and record separate evidence at the relevant gate.

## Source precedence

1. [Foundational mandate](mandate/00-fundacion.md), sections 0–100.
2. [Rust discipline and storage](mandate/01-rust-y-storage.md), sections 101–150.
3. [Generic-first design and no dynamic JSON](mandate/02-generics.md), sections 151–166.

## Complete index

| Source § | Source requirement | Design disposition | Owner / gate | Note |
|---|---|---|---|---|
| [§0](mandate/00-fundacion.md) | Nature of the mandate | Adopted | A1 / W01 |  |
| [§1](mandate/00-fundacion.md) | What North is | Adopted | A1 / W01 |  |
| [§2](mandate/00-fundacion.md) | Ecosystem and boundaries | Adopted | A1 / W01 |  |
| [§3](mandate/00-fundacion.md) | Do not start by implementing | Adopted | A7 / W02 |  |
| [§4](mandate/00-fundacion.md) | Reference-driven development | Adopted | A7 / W02 |  |
| [§5](mandate/00-fundacion.md) | Historical audit of Norte Code | Adopted | A7 / W02 |  |
| [§6](mandate/00-fundacion.md) | Astra subagents required | Adopted | A7 / W02 |  |
| [§7](mandate/00-fundacion.md) | No silent architecture decisions | Adopted | A7 / W02 |  |
| [§8](mandate/00-fundacion.md) | Classification of responsibilities | Adopted | A1 / W03 |  |
| [§9](mandate/00-fundacion.md) | Criteria for inclusion in the core | Adopted | A1 / W03 |  |
| [§10](mandate/00-fundacion.md) | Design assumptions to challenge | Adopted | A1 / W03 |  |
| [§11](mandate/00-fundacion.md) | Core hypotheses | Adopted | A1 / W03 |  |
| [§12](mandate/00-fundacion.md) | Vocabulary as an architecture decision | Adopted | A1 / W03 |  |
| [§13](mandate/00-fundacion.md) | Identity and relationships | Adopted | A1 / W03 |  |
| [§14](mandate/00-fundacion.md) | Traits as the basis of extensibility | Adopted | A5 / W04 |  |
| [§15](mandate/00-fundacion.md) | Trait design | Adopted | A5 / W04 |  |
| [§16](mandate/00-fundacion.md) | Layers and composition | Adopted | A5 / W04 |  |
| [§17](mandate/00-fundacion.md) | Strongly typed code | Adopted | A5 / W04 |  |
| [§18](mandate/00-fundacion.md) | Implementation philosophy | Adopted | A5 / W04 |  |
| [§19](mandate/00-fundacion.md) | Crate structure | Adopted | A2 / W05 | Current implementation gap: the concrete supervisor still lives in the daemon. See W05. |
| [§20](mandate/00-fundacion.md) | Norte SDK must come from crates.io | Superseded | A6 / W06 | The original source rule is preserved in the mandate. The 2026-12-15 direction adopts [one exact canonical Norte Git revision](references.md#current-norte-sdk-source). |
| [§21](mandate/00-fundacion.md) | Inference semantics | Adopted | A6 / W06 |  |
| [§22](mandate/00-fundacion.md) | Continuity and opaque responses | Adopted | A6 / W06 |  |
| [§23](mandate/00-fundacion.md) | Real, typed ICR integration | Adapted | A6 / W07 | ICR and North resolve to the same exact canonical Norte Git pin without duplicating types. The [registry override](references.md#historical-icr-compatibility-proof) is historical evidence only. |
| [§24](mandate/00-fundacion.md) | RAEP: follow the reference, do not reimplement it | Adopted | A2,A6 / W08 |  |
| [§25](mandate/00-fundacion.md) | Runtime independence from RAEP | Adopted | A2,A6 / W08 |  |
| [§26](mandate/00-fundacion.md) | Protocol journal versus domain persistence | Adopted | A3 / W09 |  |
| [§27](mandate/00-fundacion.md) | RAEP fencing | Open | A4 / W10 | Requires accepted review and atomic ordering between RAEP and the host. Fail closed until then. |
| [§28](mandate/00-fundacion.md) | Execution model | Adopted | A3 / W11 |  |
| [§29](mandate/00-fundacion.md) | A single authoritative lifecycle | Adopted | A3 / W11 |  |
| [§30](mandate/00-fundacion.md) | Terminal lifecycle | Adopted | A3 / W11 |  |
| [§31](mandate/00-fundacion.md) | Cancellation and supervision | Adopted | A3 / W11 | Supervisor embeddability remains unverified; see W05 and W11. |
| [§32](mandate/00-fundacion.md) | Concurrency and scheduling | Adopted | A3 / W11 |  |
| [§33](mandate/00-fundacion.md) | External effects and uncertainty | Adopted | A3 / W11 |  |
| [§34](mandate/00-fundacion.md) | Authoritative state | Adapted | A3 / W09 |  |
| [§35](mandate/00-fundacion.md) | Persistence | Superseded | A3 / W09 | Sections 102–106 supersede any reading that ties the domain to a database. |
| [§36](mandate/00-fundacion.md) | Concrete lessons from historical persistence | Adapted | A3 / W09 |  |
| [§37](mandate/00-fundacion.md) | Fork and rewind are out of scope | Not applicable: excluded | A1 / W01 | Do not create entities or APIs for fork or rewind. |
| [§38](mandate/00-fundacion.md) | State and inference | Adapted | A3,A6 / W06 |  |
| [§39](mandate/00-fundacion.md) | Definition of an extension | Adopted | A5 / W12 |  |
| [§40](mandate/00-fundacion.md) | No plugins at this stage | Superseded for native composition only | A5 / W01,W12 | Native Rust extensions compose through the generated host in `docs/extensions.md`; no dynamic loading, ABI, WASM, IPC plugins or hot reload. |
| [§41](mandate/00-fundacion.md) | Operations and capabilities | Adopted | A5 / W12 |  |
| [§42](mandate/00-fundacion.md) | Remove the historical disconnect in Norte Code | Adopted | A5 / W12 |  |
| [§43](mandate/00-fundacion.md) | Registration and composition | Adopted | A5 / W12 |  |
| [§44](mandate/00-fundacion.md) | Generic interactions | Adopted | A5 / W12 |  |
| [§45](mandate/00-fundacion.md) | Representations without a UI | Adopted | A5 / W12 |  |
| [§46](mandate/00-fundacion.md) | Trust model | Adopted | A4 / W10 |  |
| [§47](mandate/00-fundacion.md) | Fundamental authority | Adopted | A4 / W10 |  |
| [§48](mandate/00-fundacion.md) | Revocation and active operations | Adopted | A4 / W10 |  |
| [§49](mandate/00-fundacion.md) | Fencing and TOCTOU | Open | A4 / W10 | Requires independent race acceptance; is_current is insufficient. |
| [§50](mandate/00-fundacion.md) | Resources, credentials, and limits | Adopted | A4 / W10 |  |
| [§51](mandate/00-fundacion.md) | Error model | Adopted | A5 / W04 |  |
| [§52](mandate/00-fundacion.md) | Recovery | Adapted | A3,A6 / W13 | Separate tests for restart, reconnect, and a client without a checkpoint. |
| [§53](mandate/00-fundacion.md) | Observability | Adopted | A3,A4,A6 / W14 |  |
| [§54](mandate/00-fundacion.md) | Usage and accounting | Adopted | A3,A4,A6 / W14 |  |
| [§55](mandate/00-fundacion.md) | Daemon | Adopted | A2,A6 / W15 |  |
| [§56](mandate/00-fundacion.md) | CLI only | Adopted | A2,A6 / W15 |  |
| [§57](mandate/00-fundacion.md) | Strict communication boundary for the CLI | Adopted | A2,A6 / W05,W08,W15 |  |
| [§58](mandate/00-fundacion.md) | Minimum CLI experience | Adopted | A2,A6 / W15 |  |
| [§59](mandate/00-fundacion.md) | Configuration and deployment | Adopted | A2,A6 / W15 |  |
| [§60](mandate/00-fundacion.md) | Vertical development | Adopted | A7 / W02 |  |
| [§61](mandate/00-fundacion.md) | Complexity control | Adopted | A7 / W02 |  |
| [§62](mandate/00-fundacion.md) | No permanent intermediate states | Adopted | A7 / W02 |  |
| [§63](mandate/00-fundacion.md) | Orchestrator responsibility | Adopted | A7 / W02 |  |
| [§64](mandate/00-fundacion.md) | Subagent work | Adopted | A7 / W02 |  |
| [§65](mandate/00-fundacion.md) | Parallelism | Adopted | A7 / W02 |  |
| [§66](mandate/00-fundacion.md) | Consolidation | Adopted | A7 / W02 |  |
| [§67](mandate/00-fundacion.md) | Reporting | Adopted | A7 / W02 |  |
| [§68](mandate/00-fundacion.md) | Testing philosophy | Adopted | A7 / W16 |  |
| [§69](mandate/00-fundacion.md) | Permitted fixtures | Adopted | A7 / W16 |  |
| [§70](mandate/00-fundacion.md) | Fundamental acceptance matrix | Adopted | A7 / W16 |  |
| [§71](mandate/00-fundacion.md) | Race tests | Adopted | A7 / W16 |  |
| [§72](mandate/00-fundacion.md) | End-to-end tests | Adopted | A7 / W16 |  |
| [§73](mandate/00-fundacion.md) | Performance as an architectural property | Adopted | A2 / W17 |  |
| [§74](mandate/00-fundacion.md) | Reproducible benchmarks | Adopted | A2 / W17 |  |
| [§75](mandate/00-fundacion.md) | Measuring complexity | Adopted | A2 / W17 |  |
| [§76](mandate/00-fundacion.md) | Documentation from the start | Adopted | AGENTS,A7 / W18 |  |
| [§77](mandate/00-fundacion.md) | README | Adopted | AGENTS,A7 / W18 |  |
| [§78](mandate/00-fundacion.md) | ARCHITECTURE | Adopted | AGENTS,A7 / W18 |  |
| [§79](mandate/00-fundacion.md) | AGENTS.md | Adopted | AGENTS,A7 / W18 |  |
| [§80](mandate/00-fundacion.md) | Rust documentation | Adopted | AGENTS,A7 / W18 |  |
| [§81](mandate/00-fundacion.md) | Architectural decisions | Adopted | AGENTS,A7 / W18 |  |
| [§82](mandate/00-fundacion.md) | New repository | Adopted | AGENTS,A7 / W19 |  |
| [§83](mandate/00-fundacion.md) | Branch strategy | Adapted | AGENTS,A7 / W19 |  |
| [§84](mandate/00-fundacion.md) | Mandatory Git hygiene | Adopted | AGENTS,A7 / W19 |  |
| [§85](mandate/00-fundacion.md) | Commits | Adopted | AGENTS,A7 / W19 |  |
| [§86](mandate/00-fundacion.md) | Authorship and attribution | Adopted | AGENTS,A7 / W19 |  |
| [§87](mandate/00-fundacion.md) | Pull requests | Adopted | AGENTS,A7 / W19 |  |
| [§88](mandate/00-fundacion.md) | PR review | Adopted | AGENTS,A7 / W19 |  |
| [§89](mandate/00-fundacion.md) | Merge authorization | Adopted | AGENTS,A7 / W19 | North only, with exact-SHA CI and GitHub protections intact. |
| [§90](mandate/00-fundacion.md) | PR response and status | Adopted | AGENTS,A7 / W19 |  |
| [§91](mandate/00-fundacion.md) | Final Git state | Adopted | AGENTS,A7 / W19 |  |
| [§92](mandate/00-fundacion.md) | CI from the start | Adopted | AGENTS / W20 |  |
| [§93](mandate/00-fundacion.md) | Architecture enforcement | Adopted | AGENTS / W20 |  |
| [§94](mandate/00-fundacion.md) | Dependencies | Adopted | AGENTS / W20 |  |
| [§95](mandate/00-fundacion.md) | Distribution | Adopted | AGENTS / W20 |  |
| [§96](mandate/00-fundacion.md) | What makes North functional | Adopted | A7 / W16 |  |
| [§97](mandate/00-fundacion.md) | What makes North architecturally ready | Adopted | A7 / W16 |  |
| [§98](mandate/00-fundacion.md) | Non-goals | Not applicable: excluded | A1 / W01 | Non-goals are scope regressions if introduced, not pending work. |
| [§99](mandate/00-fundacion.md) | Final campaign report | Adopted | A7 / W02 |  |
| [§100](mandate/00-fundacion.md) | Final operating instruction | Adopted | A7 / W02 |  |
| [§101](mandate/01-rust-y-storage.md) | Recover existing engineering discipline | Adapted | AGENTS / W02 | Stricter local policy; do not import exceptions or merge permissions from other repositories. |
| [§102](mandate/01-rust-y-storage.md) | Fundamental correction: storage agnosticism | Adopted | A3 / W09 |  |
| [§103](mandate/01-rust-y-storage.md) | No concrete storage semantics in the domain | Adopted | A3 / W09 |  |
| [§104](mandate/01-rust-y-storage.md) | Storage contracts based on invariants | Adopted | A3 / W09 |  |
| [§105](mandate/01-rust-y-storage.md) | Backend composition | Adopted | A3 / W09 |  |
| [§106](mandate/01-rust-y-storage.md) | Storage conformance | Adapted | A3 / W09 | Run the same contract against memory fixtures and durable storage. Memory does not simulate reopen. |
| [§107](mandate/01-rust-y-storage.md) | Strict type safety for domain values | Adopted | A5 / W04 |  |
| [§108](mandate/01-rust-y-storage.md) | Open identifiers are not strings | Adopted | A5 / W04 |  |
| [§109](mandate/01-rust-y-storage.md) | Do not use String instead of modeling the domain | Adopted | A5 / W04 |  |
| [§110](mandate/01-rust-y-storage.md) | Newtypes and validation | Adopted | A5 / W04 |  |
| [§111](mandate/01-rust-y-storage.md) | Parse, don't validate | Adopted | A5 / W04 |  |
| [§112](mandate/01-rust-y-storage.md) | Eliminate boolean blindness | Adopted | A5 / W04 |  |
| [§113](mandate/01-rust-y-storage.md) | Make invalid states unrepresentable | Adopted | A5 / W04 |  |
| [§114](mandate/01-rust-y-storage.md) | Closed enums versus open interfaces | Adopted | A5 / W04 |  |
| [§115](mandate/01-rust-y-storage.md) | Exhaustiveness | Adopted | A5 / W04 |  |
| [§116](mandate/01-rust-y-storage.md) | JSON is not a domain model | Superseded | A5 / W21 | Sections 151–166 remove exceptions for North-owned dynamic JSON. |
| [§117](mandate/01-rust-y-storage.md) | Serde and schemas | Adapted | A5 / W21 |  |
| [§118](mandate/01-rust-y-storage.md) | Traits as open contracts, not ceremonial interfaces | Adopted | A5 / W12 |  |
| [§119](mandate/01-rust-y-storage.md) | Generics, associated types, and dynamic dispatch | Adopted | A5 / W12 |  |
| [§120](mandate/01-rust-y-storage.md) | Macros | Adopted | A5 / W12 |  |
| [§121](mandate/01-rust-y-storage.md) | Single source of truth | Adopted | A1,A5 / W05 |  |
| [§122](mandate/01-rust-y-storage.md) | Do not duplicate for dependency convenience | Adapted | A1,A5 / W05 | Do not copy Norte or RAEP types that already have an owner. |
| [§123](mandate/01-rust-y-storage.md) | Typed errors with causes preserved | Adopted | AGENTS,A5 / W04 |  |
| [§124](mandate/01-rust-y-storage.md) | Panic-free Rust | Adopted | AGENTS,A5 / W04 |  |
| [§125](mandate/01-rust-y-storage.md) | Arithmetic and monotonicity | Adopted | AGENTS,A5 / W04 |  |
| [§126](mandate/01-rust-y-storage.md) | Units and time | Adopted | AGENTS,A5 / W04 |  |
| [§127](mandate/01-rust-y-storage.md) | Ownership and borrowing | Adopted | AGENTS,A5 / W04 |  |
| [§128](mandate/01-rust-y-storage.md) | Async and concurrency | Adopted | A2,A4 / W22 |  |
| [§129](mandate/01-rust-y-storage.md) | Unsafe | Adapted | A2,A4 / W22 | Forbidden by default; any future exception requires a separate decision. |
| [§130](mandate/01-rust-y-storage.md) | Comprehensive resource bounds | Adopted | A2,A4 / W22 |  |
| [§131](mandate/01-rust-y-storage.md) | Code organization | Adopted | AGENTS / W23 |  |
| [§132](mandate/01-rust-y-storage.md) | Size and complexity | Adapted | AGENTS / W23 | A guardrail, not a reason to fragment by line count or raise the threshold without review. |
| [§133](mandate/01-rust-y-storage.md) | Duplication and abstraction | Adopted | AGENTS / W23 |  |
| [§134](mandate/01-rust-y-storage.md) | Disciplined Rust API | Adopted | AGENTS / W23 |  |
| [§135](mandate/01-rust-y-storage.md) | Configuration | Adopted | A2,AGENTS / W15 |  |
| [§136](mandate/01-rust-y-storage.md) | Documentation generated from code | Adopted | AGENTS / W18 |  |
| [§137](mandate/01-rust-y-storage.md) | Rustdoc and comments | Adopted | AGENTS / W18 |  |
| [§138](mandate/01-rust-y-storage.md) | Small, discriminating tests | Adopted | AGENTS / W23 |  |
| [§139](mandate/01-rust-y-storage.md) | Compile-time architecture verification | Adopted | AGENTS / W23 |  |
| [§140](mandate/01-rust-y-storage.md) | Mandatory Rust enforcement | Adopted | AGENTS / W23 |  |
| [§141](mandate/01-rust-y-storage.md) | Lint exceptions | Adopted | AGENTS / W23 |  |
| [§142](mandate/01-rust-y-storage.md) | Architecture enforcement through Cargo metadata | Adopted | A2,A6 / W05 |  |
| [§143](mandate/01-rust-y-storage.md) | Verify Norte SDK and ICR in the effective graph | Adapted | A6 / W07 | Check the final graph, not just the probe. |
| [§144](mandate/01-rust-y-storage.md) | Enforce semantic independence | Adapted | A2,A6 / W05 | Use graph checks, negative tests, and semantic review. Lints alone are insufficient. |
| [§145](mandate/01-rust-y-storage.md) | One verification system | Adopted | AGENTS / W20 |  |
| [§146](mandate/01-rust-y-storage.md) | Independent CI quality review | Adopted | AGENTS / W20 |  |
| [§147](mandate/01-rust-y-storage.md) | Review shared contracts before implementation | Adopted | AGENTS / W20 |  |
| [§148](mandate/01-rust-y-storage.md) | Standing AGENTS.md rules | Adopted | AGENTS / W20 |  |
| [§149](mandate/01-rust-y-storage.md) | Audit gaps we have not yet identified | Adapted | A7 / W02 | Dedicated gap audit and complete classification; lists alone do not establish conformity. |
| [§150](mandate/01-rust-y-storage.md) | Final acceptance criteria | Adopted | A7 / W16 |  |
| [§151](mandate/02-generics.md) | No dynamic JSON | Adopted | A5 / W21 |  |
| [§152](mandate/02-generics.md) | Generic-first design | Adopted | A5 / W21 |  |
| [§153](mandate/02-generics.md) | Generics versus associated types | Adopted | A5 / W21 |  |
| [§154](mandate/02-generics.md) | Tool arguments | Adopted | A5 / W21 |  |
| [§155](mandate/02-generics.md) | Validation through types | Adopted | A5 / W21 |  |
| [§156](mandate/02-generics.md) | Heterogeneous registry without losing types | Adopted | A5 / W21 |  |
| [§157](mandate/02-generics.md) | Direct deserialization | Adopted | A5 / W21 |  |
| [§158](mandate/02-generics.md) | Opaque payloads | Adapted | A5 / W21 | Not an escape hatch from typed inputs and outputs. |
| [§159](mandate/02-generics.md) | Serde is adapter-specific, not a domain requirement | Adopted | A5 / W21 |  |
| [§160](mandate/02-generics.md) | Schemas derived from types | Adopted | A5 / W21 |  |
| [§161](mandate/02-generics.md) | Apply across boundaries | Adopted | A5 / W21 |  |
| [§162](mandate/02-generics.md) | Typed layer composition | Adopted | A5 / W12 |  |
| [§163](mandate/02-generics.md) | Generic-first does not mean generic-everything | Adopted | A5 / W12 |  |
| [§164](mandate/02-generics.md) | Automated enforcement | Adopted | AGENTS,A5 / W21 |  |
| [§165](mandate/02-generics.md) | Acceptance evidence | Adopted | AGENTS,A5 / W12,W21 |  |
| [§166](mandate/02-generics.md) | Final mandate | Adopted | AGENTS,A5 / W21 |  |
