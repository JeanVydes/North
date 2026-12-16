# Sealed SQLite daemon integration

The daemon supports only Linux with the [sealed SeaORM SQLite
profile](../north-store-sql/SQLITE-SECURE.md). On other platforms the
daemon entry point returns failure before reading configuration, opening
storage or binding a listener. This is an explicit restriction, not a
claim that cross-platform binaries have been tested. Neither Memory nor
remote SQL engines are fallback choices.

Shutdown first closes registration for RAEP calls that can access storage,
then signals the existing execution lifecycle and joins accepted
generation and cancellation. The daemon also waits for
currently admitted RAEP storage calls and retains the same drain
future if the five-second deadline passes. It reports the deadline
failure only after joining those owners, leaving the leased adapter
to close its pool before releasing the lease. It does not assert
that detached WebSocket tasks have joined; their storage registration
is closed. Hard termination relies on process release and recovery.

## Provision a fresh installation

Provisioning is a separate local action, not a startup mode or migration.
Use the Linux binary built below and a dedicated service account on a
trusted local filesystem with user xattrs, advisory locks and fsync.
Every parent must be a real directory owned by the service UID or root
and not writable by group or others. Create a new private directory
owned by the service UID. Use an absolute UTF-8 path to an absent file.
Names ending in `-journal`, `-wal` or `-shm` are reserved for SQLite.
Do not run the example against an existing installation.

The workspace [Cargo configuration](../../.cargo/config.toml) sets the
native limits unless the caller overrides them. Outside the workspace,
supply the same flags explicitly. Runtime attestation still applies to
every artifact.

```sh
export LIBSQLITE3_FLAGS='SQLITE_MAX_LENGTH=131072 SQLITE_MAX_SQL_LENGTH=131072'
cargo build --locked -p north-daemon -p north-cli --features north-daemon/stock-sqlite
mkdir -m 700 "$HOME/north-fresh" &&
  target/debug/northd --provision-sqlite "$HOME/north-fresh/state.sqlite"
```

The command needs no service configuration or credentials. It runs the
adapter's native limit attestation, exclusive creation, schema checks and
inode sealing, then exits without starting a listener. Exit zero is required
before configuring the service. Existing files, symlinks and
destination sidecars are not replaced. Failure or interruption may leave
a partial file: preserve it
for diagnosis, keep the service stopped and use a different fresh path.
Do not retry by deleting files, manually copying seals, or trusting a seal
as evidence of data migration.

In `config.toml`, set `[storage]` with `backend = "sqlite"` and set `path`
to the exact provisioned file. Unknown fields and unsupported backends are rejected.
Start `northd --config <path>` with the normal service credentials.
A missing file, absent seal or incompatible format fails before readiness.
Startup does not enroll existing files or provision a replacement.

## Existing installations

The experimental database format is unsupported. No conversion is part
of startup or provisioning. If real data is found, stop ingress, require
a clean drain and verify exclusive ownership. Preserve the original
database, sidecars and configuration for separate review. Never redirect
a populated installation to a fresh path: losing receipts can cause
external effects to be repeated. A timeout or forced kill is not a clean
drain.

## Acceptance on disposable databases

Run the following after the build above, using a trusted private home.
Use the same artifact for provisioning and service startup.

```sh
python3 tests/first_inference.py
python3 tests/first_inference.py --usage-recovery
python3 tests/first_inference.py --ready-shutdown
```

Use only disposable paths. Check that provisioning is exclusive and
startup rejects missing or incompatible storage without modifying it.
Then open a freshly provisioned file via the normal service configuration.

These witnesses use the real CLI, daemon, RAEP WebSocket and Norte SDK
against a local SSE fixture. In the sealed profile, the audit reads
the typed BLOB identities and native usage from the independently
opened file. It verifies admission, one streamed completion, denials
before dispatch, no implicit provisioning, and
SIGKILL before EOF followed by recovery without a second provider
request. This is not RAEP durable replay, live-provider validation,
a bounded-time shutdown guarantee for hung storage, or a PostgreSQL
or MySQL support claim.
