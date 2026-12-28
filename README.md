# North

North supervises inference, commits execution state, and enforces host
authority. It uses Norte SDK for model bindings and inference, ICR for
reviewed facts, and RAEP 3.0 as its only protocol. It is not a coding agent
or a migration of Norte Code.

The embeddable generation supervisor lives in `north-runtime`. It accepts
native Norte SDK requests and uses the same execution path with Memory and
with the optional SQLite adapter. The daemon and the sole CLI communicate
over the official RAEP WebSocket carrier. This slice exposes a text
projection and the operator-installed model bindings, not every native SDK
output.

See the [architecture](ARCHITECTURE.md), [acceptance gates](docs/acceptance.md),
[traceability](docs/traceability.md) and [native extensions](docs/extensions.md).
The three [historical source documents](docs/mandate/) are preserved unchanged.

The stock daemon and SQLite provisioning require Linux. The default
[Memory adapter](crates/north-store-memory/README.md) bounds the number of
records it retains; its state and receipts do not survive a restart. An
explicit opt-in `persistent-memory` profile (`[storage] backend = "persistent-memory"`)
pairs `PersistentMemory` (checksummed WAL + atomic checkpoint) with RAEP's
separate durable `PersistentJournal` (with a durable observation ACK outbox).
See [longitudinal reclamation](docs/longitudinal-reclamation.md) and
[retained results](docs/retained-results.md) for exact boundaries.

For verification, install stable Rust, Rust 1.94.0, Python 3, cargo-deny
and cargo-machete. Use the [disposable relational services](docs/relational-evidence.md)
and the native SQLite build flags in the provisioning guide. Run
`sh scripts/verify.sh` from the repository root. The provider is a local
SSE fixture; no live provider credentials are needed.

Start a foreground daemon with `north service run --config <path>`. The
path is required. The daemon fails if it cannot read that file and does
not search for another. The name `config.toml` is a convention. Supply
the daemon's origin explicitly to remote CLI commands. Default `memory`
mode does not advertise durable RAEP recovery; opt-in `persistent-memory`
enables both `PersistentMemory` and RAEP's separate `PersistentJournal`.
Retained behavior results require volatile RAEP admission and are rejected
fail-closed when a durable journal is active. No package is distributed
(`private: true` / `publish = false`).

The file must be UTF-8 TOML, at most 64 KiB, with `[daemon]` and
`[supervisor]` settings, an optional `[provider]` composition and an optional
`[raep]` table. The loader rejects unknown keys, invalid settings, and legacy
JSON. The values in this local fixture example are not production defaults.

```toml
[daemon]
listen = "127.0.0.1:8080"
principal = "local-owner"
scope = "local"

[daemon.text]
binding = "text"

[agents]
directory = "/absolute/agents"

[supervisor]
parallelism = 2
recovery_bound = 16

[provider]
registry = { path = "/absolute/icr/registry", digest = "<64 lowercase hex>" }
activation_limit = 4

[provider.deployments.upstream]
service = "https://api.openai.com/v1"
proxy = "http://127.0.0.1:9000/v1"
authority = "local"
authentication = { scheme = "bearer" }
credential_env = "OPENAI_API_KEY"

[provider.bindings.text]
offering = "openai/gpt-6.3-astra"
surface = "openai/chat-completions"
deployment = "upstream"
conditions = { execution = [{ mode = "stream" }] }
```

The optional `[raep]` table accepts positive integers `replay_events` (default
1024 retained events per protocol stream) and `effect_tasks` (default 16
concurrent RAEP effect tasks per server). The separate replay-byte ceiling
can bind earlier; neither value changes inference-event limits, execution
capacity or permissions. RAEP validates its effective limits before provider
or storage startup. The daemon announces Ready only after assembling the
actual protocol server and authenticated carrier; this is not a guarantee
that a later request will be admitted.

`daemon.listen` must be a loopback socket; the typed principal and scope
identify the daemon's sole owner. Credentials come from the named environment
variable and `NORTH_DAEMON_TOKEN`, not the file.

There is one binding path. `[provider]` names one immutable ICR dataset by
absolute path and verified digest; each `bindings` entry names an offering, a
surface and a `deployments` entry. North resolves the contract, reconciles it
with the operator's commitment and materializes the native Norte SDK types;
there is no separate explicit mode. A binding may instead declare `provider`,
`wire`, `model`, `route` and `capabilities` (plus `quirks`) without ICR
coordinates, for a service the registry describes or does not: equal
coordinates never prove deployment identity, so a complete operator
declaration is admitted on its own. When ICR coordinates are present, an
explicitly declared property takes precedence over the corresponding ICR
knowledge, an omitted property uses it, and a property both omit stays
unknown; a property required to execute fails with a typed error instead. An
identity override means the resolved contract's capabilities, quirks and base
URL no longer describe the effective service, so they are not carried over.
Precedence is per property: the service base URL is ICR evidence while its
contract still applies and `deployments.<name>.service` must commit to that
same service (a trailing slash is not a different service); `proxy` is a
separate transport relocation for a gateway, private endpoint or witness and
does not change the evidenced identity; the authentication mechanism and its
credential reference are operator configuration because ICR carries neither.
`authentication` accepts `{ scheme = "none" }` (no credential reference),
`{ scheme = "bearer" }` and `{ scheme = "header", name = "..." }`; `query` and
`aws_sig_v4` are rejected explicitly before any request exists. A deployment
may also list `cache = ["explicit"]` to authorize host-marked prompt-cache
boundaries for that deployment; the resolved capabilities must also declare
the explicit mechanism, and neither fact alone grants it.
`activation_limit` bounds how many deployments and bindings one host activates.
`[daemon.text]` names the optional stock text inference binding; it no longer
carries an agent descriptor. Stock `Submit` and `north prompt` are the direct
text-inference primitive and run only on service sessions. `[agents]
directory` points to the standard Agents TOML tree (`config.toml`,
`agents/*.toml`, `prompts/`); without it the daemon discovers no agents.
Agents can be discovered and used for sessions without inference. A session
created for an agent records that kind and is never silently routed through
the stock text service: agent behavior is executed by the Agent Loop
extension's explicit operation. Any installed binding may be selected per
execution (`north prompt --binding <alias>`); the selection grants nothing
and the effective binding is authorized before admission. It chooses a
binding for one execution and is not conversational continuity. A binding
that does not resolve, an unknown deployment reference, a mismatched service
or an unavailable credential stops startup before Ready.

Native extensions may consume the host inference services
`north.inference.catalog` and `north.inference.execute` when their manifests
declare them. Which installed bindings each extension may use is explicit
operator authority, keyed by canonical extension identity:

```toml
[extension_grants."example.consumer"]
bindings = ["primary", "secondary"]
```

Absence of a grant authorizes nothing; the grant never changes the extension
alias and never grants a binding that is not installed.

Both supervisor fields are required integers. `parallelism` (1–32) sets a
separate limit for each of inference, behavior, and cancellation. The
shared inference and behavior admission queue has that same capacity.
`recovery_bound` (from `parallelism` through 1024) limits how many of the
owner's nonterminal executions can be reconciled at startup. If more are
pending, startup fails rather than reconciling a partial set.

Omit `[storage]` to select Memory. If the table is present, `backend` is
required. For Memory, set only `backend = "memory"`. For SQLite, build
with `north-daemon/stock-sqlite`, set `backend = "sqlite"`, and supply an
absolute `path` to the [provisioned, sealed
database](crates/north-daemon/SEAORM-SQLITE.md). Startup rejects invalid or
unsupported storage rather than falling back to Memory. PostgreSQL and
MySQL are not stock daemon options.

Run `north discover --endpoint <origin> --token-env NORTH_DAEMON_TOKEN`
to print the authenticated RAEP discovery result as one JSON line without
creating a session or starting inference. The environment variable holds
the bearer token. The daemon discovers the agents configured through
`[agents] directory` and exposes no operations unless a host composes them.
A trusted Linux host can instead compose the experimental
`north_daemon::run` with its own model, store, RAEP registry and scoped
grants. See the [embedding boundary](docs/extensibility-signatures.md).
A visible contract is not permission to invoke it.

The CLI is extension-agnostic: it knows only RAEP agents, resources,
attachments and operation contracts returned by discovery. It never names a
particular extension or operation. The generic commands are:

```text
north invoke   --endpoint <origin> --token-env <NAME> [--session <id>] [--agent <id>]
                 [--resource session|server|agent:<id>|execution:<id>|message:<id>|extension:<kind>:<id>]
                 [--follow] <name> <version> <json>
north submit   --endpoint <origin> --token-env <NAME> [--session <id>] [--service]
                 [--binding <alias>] <text>
north events   --endpoint <origin> --token-env <NAME> [--session <id>] [--agent <id>]
                 [--after <stream>:<sequence>] [--count <n>] [--execution <id>]
north cancel   --endpoint <origin> --token-env <NAME> [--session <id>] [--agent <id>]
                 --execution <id>
north prompt   --endpoint <origin> --token-env <NAME> [--session <id>] [--service]
                 [--binding <alias>] <text>
```

`invoke` accepts any discovered `Immediate` or `Asynchronous` operation and a JSON
input matching its discovered schema. A returned value is printed as one JSON
line; an asynchronous operation prints `{"started":"<execution>"}`. With
`--follow`, the CLI keeps consuming the RAEP event stream for that execution
and prints every event envelope as JSON until a terminal event. `events`
prints delivered RAEP event envelopes as JSON lines and stops on `--count`, on
the terminal event of `--execution`, or at transport end. `cancel` sends the
protocol `Cancel` request for a RAEP execution and prints the protocol
response. `submit` admits a message and prints `{"execution":"<id>"}` without
consuming events; `events --session <id>` can then observe them.

All remote commands accept `--session <id>` to reattach to an existing RAEP
session instead of creating one. Commands that create sessions accept
`--agent <id>` to select one discovered agent; `prompt` and `submit` use a
service session by default and reject `--agent`, because direct text inference
does not execute an agent definition. `--access controller|observe|replace:<attachment-id>` selects the
reattach access mode; `--offer <extension-name>` negotiates an arbitrary RAEP
extension mechanism. `--print-session` writes
`north: session <id> attachment <id> stream <id>` to stderr; `--keep-session`
leaves a newly created session open instead of closing it at exit.
`events --session <id> --after <stream>:<sequence>` requests replay strictly
after an explicit stream position and attaches as an observer when reattaching.
Resource selection uses the protocol `ResourceRef` kinds, never
extension-specific names.

The CLI exits `0` on success, `2` for invalid arguments, prompt or credential,
`124` when the overall deadline expires, and `1` for communication, rejection or
indeterminate execution failures. All operation-specific meaning, including
which operation to invoke and which JSON fields it accepts, comes from the
`DiscoveryResult` printed by `north discover`.

### API key references

Only the trusted daemon owner selects an endpoint and its API key reference in
the startup configuration. For credential-bearing mechanisms (bearer or key
header), set `credential_env` to the uppercase provider name followed by
`_API_KEY`, for example `SUBQ_API_KEY` for `subq`. References begin with an ASCII letter, contain only uppercase ASCII
letters, digits and underscores, and are limited to 128 bytes including the
suffix. Protect this file: the owner explicitly grants that exact lookup for
the configured deployment. SDK provider IDs may contain slashes or hyphens;
the host never normalizes them into environment variable names. ICR records,
remote requests and extension capabilities do not grant such access.
Neither credentials nor their references
belong in deployment fingerprints. This convention is not an authentication
contract for OAuth, SigV4 or temporary credentials.
