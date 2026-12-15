# Secure SQLite composition

The Linux daemon requires this profile. Other hosts can enable it with
`sqlite-secure` on Linux. Provision an absent destination explicitly,
then compose the runtime under `sqlite_open::run`. See the [daemon
instructions](../north-daemon/SEAORM-SQLITE.md) for the supported commands.

## Build and verify

Build the bundled SQLite dependency with both native limits set at 128 KiB.
The flags are **artifact-wide** and affect any other SQLite consumer
linked into that artifact. Do not use a system SQLite override or assume
workspace Cargo options are inherited by downstream builders. Do not
expose an extension loader. SeaORM currently enables the SQLx driver's
load-extension feature transitively; this adapter never configures a
loadable extension and never accepts arbitrary SQL.

```sh
LIBSQLITE3_FLAGS='SQLITE_MAX_LENGTH=131072 SQLITE_MAX_SQL_LENGTH=131072' \
  NORTH_TEST_SQLITE_ATTESTED=1 \
  cargo +1.94.0 test --locked -p north-store-sql --features sqlite-secure secure_profile
```

The adapter attests both native options on an isolated in-memory connection
before touching any deployment path. Unattested builds reject without making
a database file. The profile's witness requires a trusted private test
directory under `HOME`; do not run privileged or with an untrusted account.

Confirm that the owner-format xattr constant in `src/sqlite_open/lease.rs`
equals the SHA-256 of `src/schema/sqlite.sql`. A schema change requires an
explicit format/recovery review, a new format identity, and tests; it is
not an in-place upgrade procedure.

## Preconditions

Use a local Linux filesystem supporting exclusive advisory file locks,
inode xattrs, and file/directory fsync. Use a dedicated service UID and
a dedicated mode-0700 database directory. Every ancestor must be a real directory
owned by root or that UID and not writable by group or others. All
processes under the service UID and root administrators are trusted not
to rename, replace, edit, or reopen owned data and its sidecars outside
this protocol. The lease is cooperative, not a policy against those
principals. OS home directories on unverified network filesystems do
not satisfy the deployment contract.

Fresh creation requires exclusive absence. Existing inputs are never
enrolled. The adapter rejects a missing or mismatched inode seal and
unexplained sidecars; it does not delete or repair those files. A hot
rollback candidate must belong to the sealed private inode and have an
accepted database header. Its private rollback sidecar must be longer
than 512 bytes and begin with SQLite rollback magic. Those are eligibility
checks within the trusted directory, not general validation of hostile
journal contents. Only SQLite performs recovery. Older
TEXT-key storage is incompatible with this BLOB-key format. Copying
the old file to a new name does not migrate it. No importer or
in-place upgrade is provided. Preserve existing files and their sidecars;
do not import seal xattrs from archives.

The composition root must retain and await the owner, signal the existing
runtime shutdown and join accepted work. Do not abort it to enforce a
deadline. Dropping only the caller's completion waiter does not drop
the lease, and is not a shutdown request. Hard process termination relies
on operating-system release and recovery; destroying the live Tokio
runtime is not an awaited drain.
