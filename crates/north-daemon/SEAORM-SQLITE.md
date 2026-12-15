# Sealed SQLite daemon integration

The default daemon still opens the legacy SQLite format. On Linux, a
build with `north-daemon/seaorm-sqlite` can explicitly select
`"storage_backend": "seaorm-sqlite"` in the existing JSON configuration.
The `database` field remains an absolute private path. An unavailable
backend, unsealed file, incompatible schema, or missing file fails
before readiness. This selector never creates, converts, or falls back
to a different database. The sealed adapter requires a trusted private
path and native SQLite build limits; see
[its secure profile](../north-store-sql/SQLITE-SECURE.md).

Both profiles use one generic daemon and runtime lifecycle. Shutdown
first closes registration for RAEP calls that can access storage,
then signals the existing execution lifecycle and joins accepted
generation and cancellation. The sealed profile also waits for
currently admitted RAEP storage calls and retains the same drain
future if the five-second deadline passes. It reports the deadline
failure only after joining those owners, leaving the leased adapter
to close its pool before releasing the lease. It does not assert
that detached WebSocket tasks have joined; their storage registration
is closed. The legacy deadline still permits process exit after five
seconds. Hard termination relies on process release and recovery.

## Provision a fresh installation

Provisioning is a separate local action, not a startup mode or migration.
Use the Linux binary built below and a dedicated service account on a
trusted local filesystem with user xattrs, advisory locks and fsync.
Every parent must be a real directory owned by the service UID or root
and not writable by group or others. Create a new private directory
owned by the service UID. Use an absolute UTF-8 path to an absent file.
Names ending in `-journal`, `-wal` or `-shm` are reserved for SQLite.
Do not run the example against an existing installation.

```sh
export LIBSQLITE3_FLAGS='SQLITE_MAX_LENGTH=131072 SQLITE_MAX_SQL_LENGTH=131072'
cargo build --locked -p north-daemon -p north-cli --features north-daemon/seaorm-sqlite
mkdir -m 700 "$HOME/north-fresh" &&
  target/debug/northd --provision-sqlite "$HOME/north-fresh/state.sqlite"
```

The command needs no service configuration or credentials. It runs the
adapter's native limit attestation, exclusive creation, schema checks and
inode sealing, then exits without starting a listener. Exit zero is required
before configuring the service. A build without Linux support or the feature
rejects the action. Existing files, symlinks and destination sidecars are
not replaced. Failure or interruption may leave a partial file: preserve it
for diagnosis, keep the service stopped and use a different fresh path.
Do not retry by deleting files, manually copying seals, or trusting a seal
as evidence of data migration.

Set the daemon configuration's `database` to the exact provisioned path
and `storage_backend` to `seaorm-sqlite`. Start `northd --config <path>`
with the usual service credentials. Omitting the selector still selects
legacy SQLite. Never use the legacy adapter to open a sealed database.

## Quiescence and rollback

Do not switch a populated installation to a fresh database. For an empty
deployment rehearsal, stop ingress, signal the daemon, require clean exit
and ensure no other process owns the database. A timeout or forced kill
is not a successful drain. Keep both configurations and paths separate.
Before any new work is accepted, revert by stopping the fresh service
and restoring the previous binary and configuration against its untouched
original path. Once new work has been accepted, changing paths can lose
receipts or repeat external effects. Stop and reconcile instead. There is
no automatic copy, merge, downgrade or rollback of data.

## Acceptance on disposable databases

Run the following after the build above, using a trusted private home.
Use the same artifact for provisioning and service startup.

```sh
python3 tests/first_inference.py --seaorm-sqlite
python3 tests/first_inference.py --seaorm-sqlite --usage-recovery
python3 tests/first_inference.py --seaorm-sqlite --ready-shutdown
python3 tests/first_inference.py
```

Each sealed run first invokes the real provisioning action with an empty
environment, checks that it cannot replace v2, sealed v3, foreign or
symlinked files, and rejects a destination with a WAL sidecar. A separate
process then opens the new file through the normal configuration path.

These witnesses use the real CLI, daemon, RAEP WebSocket and Norte SDK
against a local SSE fixture. In the sealed profile, the audit reads
the typed BLOB identities and native usage from the independently
opened file. It verifies admission, one streamed completion, denials
before dispatch, no implicit provisioning or legacy mutation, and
SIGKILL before EOF followed by recovery without a second provider
request. This is not RAEP durable replay, live-provider validation,
a bounded-time shutdown guarantee for hung storage, or a PostgreSQL
or MySQL support claim.
