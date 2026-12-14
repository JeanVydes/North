# Relational Store evidence

Run the full verifier only against disposable test databases. Its locked,
all-features test invocation runs the same shared Store oracle against each
production relational driver. The GitHub verifier requires all three
named witnesses to pass on the exact candidate; a missing or ignored witness
fails the job. SQLite uses a real temporary file. Missing external services,
wrong credentials, and connection failures are test failures, not skips.

| Engine | Fixture | Endpoint |
|---|---|---|
| SQLite | Locked SQLite driver; fresh temporary file | Created by the witness |
| PostgreSQL | [Official 17.7 image](https://hub.docker.com/_/postgres/tags?name=17.7), Linux amd64 digest pinned in the workflow | `127.0.0.1:35432` |
| MySQL | [Official 8.4.7 image](https://hub.docker.com/_/mysql/tags?name=8.4.7), Linux amd64 digest pinned in the workflow | `127.0.0.1:33306` |

For local reproduction, start fresh isolated containers with the exact
images, loopback ports, initialization settings, and health probes in
`.github/workflows/verify.yml`. The database is `north_conformance`, using
the workflow's disposable fixture account. Never point the witnesses at
an existing data directory or use production credentials. Wait for both
health checks before running `sh scripts/verify.sh`.

For a targeted diagnostic, set `engine` to `sqlite`, `postgres`, or
`mysql` and run:

```sh
cargo +1.94.0 test --locked -p north-store-sql --no-default-features \
  --features "$engine" --lib -- \
  --exact "conformance::${engine}_shared_public_store_contract"
```

Record the North SHA, workflow URL, engine and pinned digest where
applicable, compiler, command, exact test outcome, and known limits. A
container health check or successful feature compilation is not Store
conformance. These isolated services test neither production TLS server
identity nor any restart, multi-process ownership, or fencing guarantee
not explicitly asserted by the shared oracle.

The Linux secure SQLite profile also requires the exact bundled build flags
listed in the workflow. They set both the native blob/row limit and the SQL
text limit; changing an external dependency alias does not create a second
native SQLite library. Use the [secure SQLite profile notes](../crates/north-store-sql/SQLITE-SECURE.md)
for the explicit provisioning and compatibility rules. Tests of that profile
do not change which adapter the daemon selects.
