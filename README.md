# North

**A supervised, host-authoritative execution runtime for AI inference and typed operations.**

North runs inference, commits execution state, enforces permissions, and streams structured observations over one protocol (**RAEP 3.0**). It stays intentionally modular: build a CLI, TUI, web app, native app, or automation client on top of the shared **`north-client`** core without reimplementing sessions, streaming, confirmation, or recovery.

> **Status:** Pre-release source repository (`publish = false`, `private: true`). Linux is required for the stock daemon (`northd`) and SQLite provisioning. The client core (`north-client`) is portable across native and `wasm32-unknown-unknown`.

---

## Why North?

| Capability | What you get |
| --- | --- |
| **Supervised execution** | Atomic admission, compare-and-set state transitions, explicit cancellation, and terminal outcomes (`completed`, `failed`, `cancelled`, `indeterminate`). |
| **Host-owned authority** | Authentication is never authorization. Every session, resource, binding, and operation is checked on the host before effects run. |
| **Provider flexibility** | Powered by **Norte SDK** bindings and **ICR** reviewed facts—no vendor lock-in, no duplicated HTTP stacks, no silent fallbacks. |
| **One protocol everywhere** | **RAEP 3.0** WebSocket (and optional cookie/bearer auth) with explicit post-application confirmation, replay windows, and gap reporting. |
| **Representation-agnostic client core** | **`north-client`** gives CLI, TUI, web, native, and mobile clients the same session, catalog, invocation, assembly, and recovery primitives. |
| **Composable extensions** | Optional native Rust extensions (for example coding agent loops, filesystem, shell, JSONL conversations, compaction) compose statically via `northd extensions sync`—never loaded dynamically. |

---

## 5-Minute Quick Start

### Prerequisites
- Linux (for `northd`)
- Rust **1.94.0** (pinned floor) and Python 3
- Optional: `cargo-deny` and `cargo-machete` for full verification

### 1. Build the daemon and CLI
```bash
cargo +1.94.0 build --locked -p north-daemon -p north-cli
```

### 2. Create a minimal config (`north.toml`)
```toml
[daemon]
listen = "127.0.0.1:8080"
principal = "local-owner"
scope = "local"

[supervisor]
parallelism = 2
recovery_bound = 16
```

### 3. Start the daemon
```bash
export NORTH_DAEMON_TOKEN="$(openssl rand -hex 24)"
./target/debug/north service run --config ./north.toml
```
Wait for `northd: ready http://127.0.0.1:8080` on stderr.

### 4. Inspect and interact with the CLI
```bash
# Discover visible agents, operations, capabilities, and limits (no session created)
./target/debug/north discover --endpoint http://127.0.0.1:8080 --token-env NORTH_DAEMON_TOKEN

# Run a prompt on a service session (requires a configured [daemon.text] + [provider] binding)
./target/debug/north prompt --endpoint http://127.0.0.1:8080 --token-env NORTH_DAEMON_TOKEN "Hello, North"

# Invoke any discovered operation by exact name, version, and JSON input
./target/debug/north invoke --endpoint http://127.0.0.1:8080 --token-env NORTH_DAEMON_TOKEN \
  --follow <name> <version> '{"key":"value"}'

# Stream events from an existing session starting strictly after a cursor
./target/debug/north events --endpoint http://127.0.0.1:8080 --token-env NORTH_DAEMON_TOKEN \
  --session <session-id> --after <stream-id>:<sequence>
```

---

## Building Your Own Client (`north-client`)

`crates/north-client` is a presentation- and platform-agnostic Client Core. It contains **no** terminal/TTY/PTY code, UI widgets, DOM, theming, agent loops, extension-specific knowledge, or storage backends.

Its transport boundary mirrors Norte's `norte-http::HttpTransport` design:

- **`ClientTransport` port:** platform-neutral trait returning a boxed `Send` future so native, browser, WASI, edge, mobile, and test hosts plug in cleanly.
- **Native (`transports::native`, enabled on non-WASM targets):** `NativeTransport::websocket` and `NativeTransport::http_sse` over `raep-net`.
- **Browser (`transports::browser`, enabled on `wasm32-unknown-unknown`):** `BrowserTransport::websocket` over `raep-web` (zero `tokio`, `Send` preserved via `spawn_local` + channels).
- **Custom / transport-free (`--no-default-features`):** zero transport dependencies; implement `ClientTransport` (or pass any `Carrier<NorthDomain>`) directly.
- **Portable clock:** `SystemClock` uses `std::time::SystemTime` on native/WASI and `web_time::SystemTime` on `wasm32-unknown-unknown`; `FixedClock` supports deterministic tests.

```rust
use north_client::{
    ClientConfig, DeliveryItem, NorthClient, SubmissionRequest, SystemClock,
    transports::native::NativeTransport,
};
use north_domain::{Message, NorthSessionTarget};

let transport = NativeTransport::websocket("http://127.0.0.1:8080", token)?;
let mut client =
    NorthClient::connect_with(&transport, ClientConfig::default(), SystemClock).await?;

let catalog = client.discover().await?;
let session = client.create_session(NorthSessionTarget::Service).await?;
let exec = client.submit(SubmissionRequest::new(Message::user("Hi"))).await?;

while let Some(item) = client.next_delivery().await? {
    if let DeliveryItem::Event(ev) = item {
        // Render or fold `ev.envelope` however your client chooses.
        client.confirm(ev.confirm)?; // Explicit single-use post-application ACK token
    }
}
client.shutdown().await?;
```

What `north-client` provides out of the box:
- **Session lifecycle:** `connect_with`, `create_session`, `attach_session`, `detach`, `close_session`, `reconnect_with`, `take_unresolved_requests`, `recover_invocation`.
- **Typed & schema-driven calls:** `discover` (`InstanceCatalog`), `read_resource`, `submit`, `invoke_typed<I, O>`, `invoke_raw`, `cancel`, `respond_interaction`, `steer`, `stream_input`.
- **Safe delivery:** non-`Clone` `ConfirmToken`, bounded early-event buffering, `next_delivery_selectable` (on `CancelSafeRead` carriers), distinct `DeliveryRecovery` states.
- **Reusable projections:** bounded `MessageAssembler` (reusing `norte_core::StreamAccumulator`) and bounded `ExecutionTracker` (lifecycle, activities, usage, open interactions).

---

## Configuration & Storage Profiles

`north.toml` must be UTF-8 TOML (≤ 64 KiB). Unknown keys and legacy JSON are rejected before startup.

| Profile | `[storage]` block | Guarantees |
| --- | --- | --- |
| **Memory (default)** | Omit or `backend = "memory"` | Fast, bounded, volatile process-local state. Does not advertise durable RAEP recovery. |
| **Persistent Memory** | `backend = "persistent-memory"`, `path = "/private/0700/dir"` | Checksummed WAL + atomic checkpoint paired with RAEP's separate `PersistentJournal` (durable ACK outbox). Retained behavior results fail closed (`Unsupported`). |
| **SQLite (optional)** | `backend = "sqlite"`, `path = "/abs/sealed.db"` | Requires `--features north-daemon/stock-sqlite` and a pre-provisioned sealed database ([guide](crates/north-daemon/SEAORM-SQLITE.md)). |

### Adding model providers & agents
```toml
[daemon.text]
binding = "text"

[agents]
directory = "/absolute/agents"

[provider]
registry = { path = "/absolute/icr/registry", digest = "<64 lowercase hex>" }
activation_limit = 4

[provider.deployments.upstream]
service = "https://api.openai.com/v1"
authentication = { scheme = "bearer" }
credential_env = "OPENAI_API_KEY"

[provider.bindings.text]
offering = "openai/gpt-6.3-astra"
surface = "openai/chat-completions"
deployment = "upstream"
conditions = { execution = [{ mode = "stream" }] }

[raep]
replay_events = 1024
effect_tasks = 16
```

- **Bindings:** either resolve from an immutable **ICR** registry or supply a complete explicit operator declaration (`provider`, `wire`, `model`, `route`, `capabilities`).
- **Extension grants:** extensions receive no model access by default; grant exact aliases with `[extension_grants."<id>"] bindings = ["..."]`.
- **Per-execution selection:** `north prompt --binding <alias>` selects an installed binding for one execution (still authorized by the host).
- **Direct inference vs. agents:** `north prompt` / `submit` run only on service sessions. Agent sessions carry their configured kind and run via an explicit extension operation (such as Agent Loop).

---

## Security & Credentials

- `daemon.listen` must be a **loopback** socket.
- Secrets never live in `north.toml`, URLs, logs, or deployment fingerprints.
- Supply the daemon bearer token via `NORTH_DAEMON_TOKEN` and provider keys via uppercase `<PROVIDER>_API_KEY` env vars (max 128 bytes, ASCII uppercase/digits/underscore).
- Supported deployment auth schemes: `none`, `bearer`, and `header`. `query` and `aws_sig_v4` are rejected explicitly.
- Host-marked prompt caching requires both `cache = ["explicit"]` on the deployment and matching resolved capabilities.

---

## CLI Exit Codes

| Code | Meaning |
| --- | --- |
| `0` | Success |
| `1` | Transport failure, host rejection, or indeterminate execution |
| `2` | Invalid arguments, prompt, or credential |
| `124` | Overall deadline expired |

All remote commands accept `--session <id>`, `--access controller|observe|replace:<attachment-id>`, `--offer <extension-name>`, `--print-session`, and `--keep-session`.

---

## Ecosystem Map

| Repository | Responsibility |
| --- | --- |
| **Norte** | Native provider SDK, messages, streaming, tools, transports, and `norte-otel` telemetry. |
| **ICR** | Immutable capability registry, offerings, resolution, and provenance. |
| **RAEP** | Generic remote protocol, sessions, receipts, replay, authority, and client/server carriers. |
| **North** (this repo) | Runtime supervision, standard domains, daemon, CLI, `north-client`, storage adapters. |
| **NorthExtensions** | Optional native extensions (Agent Loop, filesystem, shell/PTY, JSONL conversations, compaction). |

---

## Verification

Run the full verification gate from the repository root:
```bash
sh scripts/verify.sh
```
The built-in verification witnesses use a deterministic local SSE fixture—no live provider credentials required.

---

## Documentation

- [Architecture](ARCHITECTURE.md) · [Boundaries](docs/boundaries.md) · [Traceability](docs/traceability.md)
- [Acceptance ledger](docs/acceptance.md) · [Block 5 verification](docs/block5-verification.md) · [Benchmarks](docs/benchmarks.md)
- [Storage correction](docs/storage-correction.md) · [Longitudinal reclamation](docs/longitudinal-reclamation.md) · [Retained results](docs/retained-results.md)
- [Native extensions](docs/extensions.md) · [Embedding boundary](docs/extensibility-signatures.md) · [SQLite provisioning](crates/north-daemon/SEAORM-SQLITE.md)
- [Historical mandate documents](docs/mandate/) (preserved unchanged) · [Relational evidence](docs/relational-evidence.md)
