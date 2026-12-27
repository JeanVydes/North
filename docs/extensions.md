# Native extensions

North composes native Rust extensions declared in its existing TOML
configuration. The user never writes integration code: North synchronizes Git
sources, generates a private Cargo project, compiles one composed host
executable and, at daemon startup, replaces the stock launcher process with
that executable. The stock daemon and the composed host run the same daemon
service path; the only difference is an empty or populated extension
composition.

This supersedes the previous prohibition on plugins for this narrowly defined
mechanism only. There is no dynamic loading, custom ABI, FFI, WebAssembly,
plugin subprocess protocol, hot loading, universal invocation interface,
JSON communication between extensions, global event bus, or extension policy
engine. Extensions communicate by direct typed Rust calls through services
they publish.

## Crates and boundaries

- `north-extension-api` — canonical identities, service-contract declaration,
  lifecycle trait, initialization context and composition errors. It does not
  depend on the runtime, daemon, RAEP, Norte SDK, ICR, storage or Cargo.
- `north-extension-host` — configuration and manifest decoding, Git source
  resolution, graph validation, lockfile, generated project construction,
  artifact publication, registry and lifecycle management.
- `north-daemon` — trusted composition of the host with the operational
  daemon, including `start_composed` for the generated executable.
- `north-cli` — existing RAEP client behavior plus thin forwarding of
  `north extensions …` to the sibling `northd` administration entrypoint. It
  does not depend on the host or daemon crates.

The generated host is an external artifact built into the instance sidecar;
it is not a workspace member and the user never edits its sources.

## Configuration

Extensions are declared beside the existing daemon configuration:

```toml
[extensions]
example = "plugin-name"
```

```toml
[extensions]
example = { name = "plugin-name", version = "0.1", disabled = false }
```

```toml
[extensions]
example = {
  git = "https://github.com/owner/repository",
  rev = "0123456789abcdef0123456789abcdef01234567",
  disabled = false,
}
```

For a repository containing several packages, add `package =
"north-conversations-extension"`; the package defaults to the alias when
omitted. The TOML key is a local alias, never the canonical extension
identity. `disabled` defaults to false. Omitting `[extensions]` means no
extensions. Disabled extensions are structurally validated but are not
resolved, initialized, published or counted in the active graph, and they
cannot satisfy an enabled requirement.

Registry declarations are recognized but not implemented: enabling one fails
synchronization with an explicit unsupported-source error. Only Git sources
are synchronized. Revisions must be full lowercase 40-character commit IDs;
branches, short IDs and `HEAD` are rejected. HTTPS repositories and explicit
absolute local `file://` Git URLs are supported. URL credentials, queries,
fragments, shell command sources and arbitrary commands from configuration
are rejected.

## Manifest

Each installable package carries `extension.toml` beside its `Cargo.toml`:

```toml
[extension]
id = "north.conversations"
name = "Conversations"
version = "0.1.0"
description = "Persistent conversational histories"
license = "MIT"
repository = "https://github.com/JeanVydes/NorthExtensions"

[compatibility]
extension_api = "0.1.0"

[provides."north.conversations.store"]
version = "0.1.0"
```

A consumer declares requirements instead:

```toml
[requires."north.conversations.store"]
version = "0.1.0"
cardinality = "exactly-one"
```

Cardinalities are `exactly-one`, `zero-or-one`, `one-or-more` and
`zero-or-more`. The manifest version must equal the selected Cargo package
version, and `extension_api` must target the host API generation. Manifest
text is descriptive metadata, never authority or provenance; actual origin
is the resolved Git source recorded in the lockfile. Manifests may not carry
entrypoints, scripts or loading directives: the Rust entrypoint is fixed by
convention.

## Entrypoint and lifecycle

Every installable package exposes exactly:

```rust
pub fn extension() -> Box<dyn Extension>;
```

The factory only constructs an uninitialized instance: no filesystem, network
or provider effects, no tasks, no other extension. The host then calls:

```rust
#[async_trait]
pub trait Extension: Send {
    async fn initialize(
        &mut self,
        context: &mut ExtensionContext<'_>,
    ) -> Result<(), ExtensionError>;
    async fn shutdown(&mut self) -> Result<(), ExtensionError>;
}
```

Initialization receives the extension's own directory and access only to
declared dependencies, and returns only when its published services are
usable. Shutdown settles only extension-owned activity and releases its
resources; it never shuts down providers other extensions still use. Cleanup
must be safe after partial initialization failure. There are deliberately no
`invoke`, `dispatch`, `cancel_operation`, `subscribe` or `handle_event`
methods: the host owns composition and lifecycle, never extension behavior.
An extension may internally use actors, channels, workers or locks; North
neither knows nor supervises those mechanisms.

## Host-owned inference services

North also provides two host-owned services to extensions that declare them:
`north.inference.catalog` (`ModelCatalog`: installed bindings, effective
capabilities, selection by alias or independent provider/model identity,
explicit default) and `north.inference.execute` (`InferenceService`: one
supervised native `ModelRequest` returning the execution identity and the
complete `Accumulated` result and optional continuity evidence). They are owned by North, never by an
extension; extension manifests may not provide those identities.

Installed bindings are exposed per consumer only through explicit operator
authority:

```toml
[extension_grants."example.consumer"]
bindings = ["primary", "secondary"]
```

The grant is keyed by canonical `ExtensionId`, not by installation alias.
Absence of a grant means no model is authorized; a manifest requirement
grants nothing. Every grant alias must name an installed binding, and a
configured default binding is exposed only when authorized. The catalog is
deterministic and performs no network or ICR work; inference rechecks
authority and runs through the existing supervisor admission, model binding
and settlement.

When a result contains native continuity tokens, North issues an opaque
HMAC-SHA256 proof bound to the consuming extension and exact effective
deployment. Consumers retain the proof with its native message and submit
indexed proofs on subsequent requests. North verifies them before admission.
The proof authenticates token issuance and grants no model authority. The
composed instance stores a private signing key in its instance directory.
Embedded hosts without a persistent instance directory use an ephemeral key,
so their proofs cannot be verified after restart. No token ledger is kept.

## Typed services and injection

The shared API names contracts; concrete service interfaces belong to their
capability crates:

```rust
pub trait ServiceContract: 'static {
    type Service: ?Sized + Send + Sync + 'static;
    const ID: &'static str;
    const VERSION: &'static str;
}
```

During initialization only, `ExtensionContext` offers `directory()`,
`publish`, `require`, `optional` and `require_all`. Consumers keep the typed
`Arc` references they receive and call them directly afterwards; North does
not participate in those calls. The context is not retained, is not a service
locator and exposes no registry, raw `TypeId` or dynamic invocation. Type
erasure exists only inside the host registry boundary, using safe `Any`
storage with process-local type verification; a matching name with a
different Rust type fails explicitly. `ServiceId` and semantic version are
the declarative identities.

## Dependency graph

Requirements resolve by `ServiceId` and compatible declared version against
enabled providers only, before any factory runs. Missing requirements,
incompatible versions, ambiguous singletons, self-dependencies, cycles,
duplicate canonical extension identities, undeclared publication or access,
duplicate publication and missing promised publications are explicit errors.
Nothing is auto-installed and no provider is chosen arbitrarily. Multiple
providers are supported for multi-provider cardinalities and are returned in
deterministic canonical identity order. Initialization order is topological
with canonical identity tie-breaking; shutdown is the exact reverse. A
service becomes visible only after its provider initializes successfully and
publishes its full declared set; staged publications from a failed provider
are discarded and previously initialized instances are stopped in reverse.
All active extensions must initialize before the daemon announces readiness.

Multi-provider publication is the whole contribution mechanism: two
extensions may publish the same contract and a consumer receives both through
`require_all`, interpreting them according to its own contract. North does
not interpret tool names, schemas, agents, MCP or permissions.

## Internal architecture example

A service may be backed by a bounded channel whose worker the provider owns:

```rust
pub struct WorkerHandle {
    commands: tokio::sync::mpsc::Sender<Command>,
}

enum Command {
    Execute {
        request: Request,
        response: tokio::sync::oneshot::Sender<Result<Response, WorkerError>>,
    },
}

impl WorkerHandle {
    pub async fn execute(
        &self,
        request: Request,
    ) -> Result<Response, WorkerError> {
        let (reply, await_reply) = tokio::sync::oneshot::channel();
        self.commands
            .send(Command::Execute { request, response: reply })
            .await
            .map_err(|_| WorkerError::Closed)?;
        await_reply.map_err(|_| WorkerError::Closed)?
    }
}
```

The host calls only `initialize`/`shutdown`; channel capacity, backpressure,
cancellation and worker ownership belong to the extension. The functional
fixtures under `fixtures/extensions/` demonstrate exactly this shape with a
real provider, consumer and observer.

## Directories

For `/path/to/north.toml` the instance sidecar is
`/path/to/north.toml.extensions/` containing `extensions.lock`, `sources/`,
`builds/`, `staging/`, `locks/` and `plugins/<canonical-extension-id>/`.
Aliases never name persistent directories, so plugin data survives alias
changes, disabling and re-enabling. Disabling never deletes a directory.
Host-managed trees use private permissions, bounded reads and typed limit
errors (configuration 64 KiB, manifest 64 KiB, lockfile 1 MiB, 128 configured
extensions, 128 provided/required services per extension, 4096 relationships,
1 MiB generated source). North does not parse extension-owned configuration
or data inside an assigned root.

## Synchronization, lockfile and artifacts

Normal daemon startup never fetches, resolves or compiles. Synchronization is
explicit:

```bash
northd extensions sync --config /path/to/north.toml --north-rev <full-sha>
northd extensions list --config /path/to/north.toml
northd extensions graph --config /path/to/north.toml
```

The first synchronization requires `--north-rev` naming the canonical North
commit. Later synchronizations reuse the locked revision unless explicitly
changed. The administration commands always compose against the canonical
`JeanVydes/North` source; local candidate sources exist only in library-level
test infrastructure for the acceptance fixtures.
`extensions.lock` is a versioned typed TOML committing the North source and
revision, API version, launcher format, composition digest, declaration
digest, feature set, build profile, artifact digest, Cargo lock digest,
target, compiler identity and each enabled extension's resolved origin and
manifest digest. `extensions list` reports each declaration as resolved,
unresolved or disabled by matching the canonical origin (never the alias),
and `extensions graph` refuses to present an outdated graph as current.
Synchronization holds an exclusive operating-system file lock (released
automatically on process exit, including SIGKILL), validates the graph,
reads `Cargo.toml` and `extension.toml` only as tracked regular files from the
exact requested Git revision, parses the committed blob bytes and requires the
working-tree manifests to be byte-identical to them (an ignored, untracked or
locally substituted manifest never participates), generates the project from typed structures, compiles with Cargo `--locked`, verifies one
canonical identity per shared crate, publishes the artifact only after
successful compilation and digest verification, and atomically replaces the
lockfile. A failed synchronization preserves the previous artifact and
lockfile; an unchanged synchronization reuses the verified artifact.

Artifacts are immutable and content-addressed at
`builds/<composition>/<artifact-digest>/north-composed-host`, with the
generated `Cargo.lock` retained beside them. The synchronized record is
published last, so a failed synchronization always leaves the previous
lockfile and its artifact valid, and different bytes are never written over an
existing content address. Lockfile entries are validated semantically:
digests are typed lowercase hex, the extension API and launcher formats must
be compatible, profile and features are closed sets, and canonical extension
identities, aliases and service requirements must be unique and valid.
Artifact paths are derived from validated identities, never read from the
document. Manifest digests and compiler identity are build provenance, never
runtime secrets or plugin data. Loading rejects unknown lockfile formats and
malformed documents without rewriting them.

## Startup and shutdown

With no enabled extension `northd --config …` and `north service run
--config …` execute the stock path unchanged. With enabled extensions the
stock launcher validates active declarations against the lockfile and
artifact digest, refuses stale or corrupted compositions instead of running
them, and replaces itself with the composed host on Linux, forwarding only
the configuration path. The composed host re-verifies its embedded
composition against the lockfile before initializing anything, registers
SIGINT/SIGTERM before extension work, initializes providers in dependency
order, and announces readiness only when extension and RAEP readiness both
hold. On shutdown it closes external admission, drains admitted work, then
stops extensions in reverse order and releases the registry. A timeout is
never reported as successful shutdown; extension-owned termination semantics
belong to the extension.

Changes to enabled code composition require synchronization and restart.
Ordinary runtime configuration and plugin-local configuration changes do not
require recompilation. A dev-profile artifact is never reused for a release
synchronization: the profile is part of the composition identity, while the
Cargo profile argument and its output directory remain distinct concepts.

## Trust model

Installing a native Git extension authorizes execution of its Rust code and
build-time code with the installing account's operating-system permissions.
Builds run with an explicit environment allowlist: provider credentials and
the daemon token are not inherited. This does not claim filesystem isolation
or sandboxing from trusted native code; the assigned directory is an
ownership convention. License, display name and repository metadata confer
no trust. There is no marketplace, hot reload or ABI stability promise.

## Writing an independent extension

1. Create a Cargo package depending on `north-extension-api` at the pinned
   North revision, with `extension.toml` beside `Cargo.toml`.
2. Define the service contract in the capability crate that owns the
   contract, implement the service (any internal architecture), and expose
   `pub fn extension() -> Box<dyn Extension>`.
3. In a consumer package, depend on the owning capability contract (or its
   `contract`/`wire_contract` module; do not create redundant `*-contract`
   crates) — not on a provider implementation — declare the requirement with
   its cardinality, and call the injected typed service directly.
4. Declare both packages by Git URL and exact revision in `north.toml`,
   run `northd extensions sync`, then start the daemon normally.

The packages under `fixtures/extensions/` are a complete working provider,
consumer and observer example and run through the acceptance suite in
`crates/north-extension-host/tests/`.

## Operation contribution

An extension that needs to expose behavior over RAEP requires the host-owned
`north.operations.contribute` service (0.1.0). It implements
`north_operation_api::OperationSource`: `register` receives a bounded
`OperationRegistrar` exposing typed RAEP registration and a `Behavior`
capability, and `authorize` states which exact scope checks it is willing to
serve. Registration alone grants nothing: the daemon asks the source for each
invocation and independently enforces its grants and revocation.

The contributed operation identity and version must be provided by the
contributing extension's validated manifest. The host binds authorization to
that exact identity. Duplicate identities and incomplete or unauthorized
registration fail composition before readiness. Contributions cannot be added
after the registry is closed.

Read-only registration rejects mutating descriptors. Supervised registration
installs a host-owned RAEP adapter around the contributor's typed work.
North derives the execution identity from the authenticated invocation and
uses the existing supervisor to admit work, preserve observations and settle
the result. The adapter signals cancellation and waits for physical settlement
before reclaiming capacity. An uncooperative body can delay shutdown.
Other callers of `admit_behavior` retain cancellation-by-drop semantics.
An interruption after a possible effect remains indeterminate.

## Shell tool environment note

The SDK `ShellTool` calls `command.env_clear()`, clearing the entire inherited
environment (not only `PATH`). `north-shell` passes no default host `PATH` and
does not currently expose an `env` or `PATH` field in `config.toml` (which uses
`deny_unknown_fields`). Host toolchains such as `rustc` (via `rustup` shims)
and the system linker `cc` are therefore not found by default unless referenced
explicitly or supplied through per-request `env` when exposed by the caller.
