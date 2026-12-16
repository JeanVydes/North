# North

North supervises inference, commits execution state, and enforces host
authority. It uses Norte SDK for model bindings and inference, ICR for
reviewed facts, and RAEP 2 as its only protocol. It is not a coding agent
or a migration of Norte Code.

The embeddable generation supervisor lives in `north-runtime`. It accepts
native Norte SDK requests and uses the same execution path for the daemon's
SQLite adapter and the independent [volatile Memory adapter](crates/north-store-memory/README.md).
Memory can be embedded by hosts; it is not a daemon configuration option.
The daemon and the sole CLI communicate over the official RAEP WebSocket carrier. This slice exposes a
text projection and one configured model binding; it does not expose every
native SDK output over RAEP.

See the [architecture](ARCHITECTURE.md), [acceptance gates](docs/acceptance.md),
and [traceability](docs/traceability.md). The three [historical source
documents](docs/mandate/) are preserved unchanged.

The Linux daemon defaults to volatile Memory when `database` is absent.
It retains at most 128 session records and 128 execution records per
instance, including closed and terminal records. Restart loses state; it
does not provide durable recovery. For explicit persistence, build with
`north-daemon/stock-sqlite` and configure a [provisioned, sealed SQLite
database](crates/north-daemon/SEAORM-SQLITE.md). Invalid or unsupported
persistence is rejected, never replaced by Memory. Other platforms reject
daemon startup and provisioning.

For verification, install stable Rust, Rust 1.94.0, Python 3, cargo-deny
and cargo-machete. Use the [disposable relational services](docs/relational-evidence.md)
and the native SQLite build flags in the provisioning guide. Run
`sh scripts/verify.sh` from the repository root. The provider is a local
SSE fixture; no live provider credentials are needed.

Start a foreground daemon with `north service run --config <path>` and
supply its origin explicitly to the CLI. This slice does not advertise
durable RAEP recovery, protected controller responses, or legacy
compatibility. The SQLite adapter rejects the previous schema rather than
modifying existing files. No package is distributed.

Run `north discover --endpoint <origin> --token-env NORTH_DAEMON_TOKEN`
to print the authenticated RAEP discovery result as one JSON line without
creating a session or starting inference. The environment variable holds
the bearer token. The standard daemon exposes one agent and no operations.
A trusted Linux host can instead compose the experimental
`north_daemon::run` with its own model, store, RAEP registry and scoped
grants. See the [embedding boundary](docs/extensibility-signatures.md).
A visible contract is not permission to invoke it.

### API key references

Only the trusted daemon owner selects an endpoint and its API key reference in
the startup configuration. For the bearer-key adapter, set `credential_env` to
the uppercase provider name followed by `_API_KEY`, for example `SUBQ_API_KEY`
for `subq`. References begin with an ASCII letter, contain only uppercase ASCII
letters, digits and underscores, and are limited to 128 bytes including the
suffix. Protect this file: the owner explicitly grants that exact lookup for
the configured deployment. SDK provider IDs may contain slashes or hyphens;
the host never normalizes them into environment variable names. ICR records,
remote requests and extension capabilities do not grant such access.
Neither credentials nor their references
belong in deployment fingerprints. This convention is not an authentication
contract for OAuth, SigV4 or temporary credentials.
