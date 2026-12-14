# Remote database write ownership prototype

Status: isolated follow-up; no production open path or automatic process recovery claim.

A remote database has one durable owner row. Claim requires a vacant row,
increments its nonnegative signed 64-bit epoch under an exclusive row lock,
and returns the exact epoch only after commit. It never expires automatically.
Checked overflow, stale ownership, or a failed or ambiguous commit returns
no authority. The product must not assume that the old claim did not commit.

Each write transaction validates the exact epoch under a shared row lock at
its first query; that lock lasts through commit. Recovery enumeration also
requires live ownership and a coherent read transaction. A new epoch cannot
commit while a previous validated write transaction holds the row. Pooled
connections are interchangeable: authority is validated in the transaction,
not inferred from connection or login identity. This owner row is database
wide for the adapter's existing single-owner composition, not a service
registry or a resource-level authorization grant.

The host may release a matching epoch only after intake is closed and the
supervisor, owned storage futures and outstanding local external effects
have drained. Normal release does not occur on Drop. No stale-epoch,
force-clear, timeout or healthy-owner takeover path exists. After an
ungraceful death the durable held row may require an independently approved
operator recovery procedure. That procedure would first establish
quiescence of the previous writer; it is not implemented or authorized by
this prototype. An SQL epoch cannot retract an external effect authorized
by a previously committed Start. It is neither a carrier fence nor a
guarantee of remote process-crash liveness.

PostgreSQL 17 and MySQL 8.4 test fixtures use real concurrent pool
connections: leave a shared lock held, require failures from both claim and
release on other connections, then commit, release, and reacquire. On the
same pool, stale admission and recovery enumeration fail while the new
epoch works and the rejected admission leaves no receipt. The same fixture starts a child process which claims, admits, and commits
Start before signaling readiness. The parent kills and joins it, verifies
normal claim still fails, and proves the active record remains unchanged.
It neither clears the epoch nor retries the external effect. These
witnesses run within each remote shared-contract CI test; no extra
service, production bootstrap, or TLS claim is introduced. The guard used
by real mutation transactions is always compiled. Claim and release remain
fixture-only until production open, verified TLS and drained shutdown can
consume them without exposing a bypass. These tests must execute before
claiming per-engine ownership evidence.

References: [PostgreSQL row-lock compatibility](https://www.postgresql.org/docs/17/explicit-locking.html#LOCKING-ROWS)
and [MySQL InnoDB locking reads and NOWAIT](https://dev.mysql.com/doc/refman/8.4/en/innodb-locking-reads.html).
Do not substitute PostgreSQL FOR KEY SHARE: updates that do not change the
primary key need not conflict with it. Future production connection setup
must require verified TLS identity at initial dial and cannot hand out a
store before the ownership and schema checks pass.
