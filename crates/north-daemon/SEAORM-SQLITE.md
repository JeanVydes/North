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

## Local binary witness

The test-only fixture provisions a fresh sealed database through the
adapter API. It is not a production provisioning command. Test paths
are built under a private directory below the current Linux home, not
through a world-writable temporary ancestor.

```sh
export LIBSQLITE3_FLAGS='SQLITE_MAX_LENGTH=131072 SQLITE_MAX_SQL_LENGTH=131072'
cargo build --locked -p north-daemon -p north-cli --features north-daemon/seaorm-sqlite
python3 tests/first_inference.py --seaorm-sqlite
python3 tests/first_inference.py --seaorm-sqlite --usage-recovery
python3 tests/first_inference.py
```

These witnesses use the real CLI, daemon, RAEP WebSocket and Norte SDK
against a local SSE fixture. In the sealed profile, the audit reads
the typed BLOB identities and native usage from the independently
opened file. It verifies admission, one streamed completion, denials
before dispatch, no implicit provisioning or legacy mutation, and
SIGKILL before EOF followed by recovery without a second provider
request. This is not RAEP durable replay, live-provider validation,
a bounded-time shutdown guarantee for hung storage, or a PostgreSQL
or MySQL support claim.
