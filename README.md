# North

North is Rust infrastructure for inference runtimes. It admits and supervises executions, preserves state and identity, and enforces authority. Consumers decide what to do with the results. North is neither a coding agent nor a migration of Norte Code.

**Status: implementation under review, not a release candidate.** The daemon and the CLI communicate over RAEP 2 on WebSocket. The CLI uses `raep-client` and is the only client application in this project. The initial execution path supports text inference through Norte SDK, explicit or ICR-verified binding selection, and SQLite behind a portable storage contract. ICR supplies evidence about bindings and capabilities, not permissions. Execution supervision still lives in the daemon; an independently embeddable execution runtime has not been verified. No package is distributed.

See the [normative architecture](ARCHITECTURE.md), [requirements traceability](docs/traceability.md), and [acceptance gates](docs/acceptance.md). The [original mandate documents](docs/mandate/) are preserved unchanged as historical sources.

## Verify from source

The [verification guide](docs/verification.md) covers clean installation and measurement. On Linux, with stable Rust, Rust 1.89.0, Python 3, cargo-deny, and cargo-machete, run `sh scripts/verify.sh`. The suite uses the real binaries and a deterministic local SSE provider. It needs no service credentials and makes no live inference requests. The ICR test uses the locked registry revision, not a sibling checkout.

Start a local instance with an explicit locator in a private directory:

```sh
install -d -m 700 "$HOME/.north-instance"
north service run --config profile.json --instance "$HOME/.north-instance/north.instance"
# In another terminal:
north service status --instance "$HOME/.north-instance/north.instance"
```

`status` checks the configured application and boot identity over RAEP. It is not a separate authentication mechanism. It neither uses the owner's token nor requests inference. Stop the foreground process with Ctrl-C. For data access, supply the endpoint explicitly, for example with `north prompt --endpoint …`.

To discover the catalog visible to the caller without creating a session, set the bearer token in the indicated environment variable and run:

```sh
north discover --endpoint http://127.0.0.1:8123 --token-env NORTH_DAEMON_TOKEN
```

The JSON output includes visible agents, resources, and contracts with their versions and schemas. `negotiated` describes this connection, not all daemon capabilities. Discovery does not grant permission to invoke a contract.

To read the retained prefix of an open session without taking control:

```sh
north observe --endpoint http://127.0.0.1:8123 --token-env NORTH_DAEMON_TOKEN --session "$SESSION_ID"
```

The CLI returns a bounded JSON projection of text and terminal states. It does not start execution, close the session, or send ACK. This is not general history: the command fails if the origin is missing, a visible execution is unfinished, or the projection exceeds its bounds. You need an authorized open session ID; `north prompt` still closes its own session.

The production composition has not verified durable replay after restart, recovery from an acknowledged cursor, or fencing for controller responses. It does not advertise those capabilities. North includes no plugins, additional client applications, or RAEP 1 compatibility.
