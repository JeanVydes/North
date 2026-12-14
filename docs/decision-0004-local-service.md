# Decision 0004: observing a local foreground North service

**Implemented local W15 slice, not closure of the release gate.**
No change to execution/recovery semantics. Scope:
Linux, one trusted OS account, local filesystem, foreground daemon. See
[mandate §§55–59, 96](mandate/00-fundacion.md), [W15](acceptance.md) and
[H08](historical-gaps.md). The question is whether the expected local instance
answered *now*, not whether a particular execution succeeded.

## Keep process ownership with the launcher

Keep `north service run --config …` as Unix exec of the trusted daemon.
The daemon alone parses root configuration and applies defaults. A foreground
terminal or supervising OS process delivers SIGINT/SIGTERM to its own job
and observes exit. §96 requires a proper stop; §57B lists possible management
commands, not a requirement for a PID file, CLI stop, systemd installation,
log reader, background launcher or restart policy. Never locate or signal
a process via a stored PID. Existing shutdown handling in
`crates/north-daemon/src/main.rs` needs a real stop test, not a new API.

Provide an opt-in local status check using an explicit absolute locator path
supplied to both processes. No path search in projects or fallback to an
endpoint from user input. This is private launch metadata, not a runtime
store, control socket, command queue, HTTP endpoint or alternative protocol.
The CLI service layer validates it; its RAEP client gets only the bounded
connection inputs. No service-to-runtime imports or daemon credentials.
An explicit remote client connection remains separate; a status result
never selects a destination for an owner credential.

## Locator lifetime and replacement

1. Require a dedicated existing directory owned by the effective user, mode
   0700, with trusted ancestors (root or that user, no group/world writes).
   Reject dot components, symlinks and missing parents. Resolve one component
   at a time relative to pinned directory descriptors, starting at root,
   with no-follow and directory checks on **each** open. Use safe Unix
   wrappers compatible with Rust 1.89, not North-owned unsafe code. A path
   canonicalization followed by open, or no-follow on the leaf alone, races.
2. Use a reserved basename. Open relative to that directory with no-follow,
   close-on-exec and nonblocking flags; only the daemon can create, exclusively
   with mode 0600 on absence. Require by descriptor a regular single-link
   file, matching owner and mode. Reject special files before data I/O.
   An existing file must be empty or recognizable locator metadata before
   reuse; never truncate an unrelated file. Keep it separate from config,
   secrets and storage.
3. Daemon takes an exclusive nonblocking `std::fs::File::try_lock` (Rust
   1.89) before writing or serving. No truncation on open. Keep that locked
   description alive, not inherited, until shutdown completes. Never rename
   over or unlink the lock inode. After bind and host initialization, write
   a bounded, versioned typed record in place: actual loopback SocketAddr
   with nonzero port, fresh random public boot identifier and independent
   high-entropy per-boot discovery credential. No PID, owner or provider key.
   No redirects, DNS, arbitrary URLs, userinfo or remote addresses. Use the
   fixed RAEP route. Reject incomplete, oversized, duplicate or unknown
   fields. A torn write is unavailable, not an instruction to repair.
4. Status opens independently. A successful lock means **no active holder**:
   release it and do not connect. Only WouldBlock permits a probe; other lock
   errors fail closed. Read a bounded snapshot and re-walk the path before
   dialing and after the RAEP exchange. Compare directory and file device
   and inode, ownership, modes, link count, exact snapshot and continued lock
   contention with the original handle retained. Reject any change or error;
   retry only as a new bounded observation. Never mutate from status.
   On restart generate both identifiers anew; old bytes alone prove nothing.

Locks are advisory. Contention does not identify the holder, and pre/post
checks cannot exclude every intermediate replacement. Acquiring a lock and
invalidating the previous record are not a single filesystem operation.
The old discovery-only credential may fit a stale record in that window;
this is why the status request must never use an owner credential. This assumes cooperating
processes and a trusted local namespace, not hostile same-user processes,
privileged attackers, network filesystems or cryptographic server attestation.
A lost or replaced path cannot safely be used to infer global singleton
ownership. Do not start a second instance automatically on probe failure.

## Authenticate narrowly, then check the application

At RAEP revision `b086a9bd4074fc854b6373781d1b818ea224f4bb`:

- `raep-net/src/websocket.rs` sends bearer at upgrade.
  `raep-http/src/websocket/upgrade.rs` authenticates **before** upgrade and
  only then sends Hello. Thus even a failed identity check can disclose the
  presented token to a replacement listener. Never send the normal bearer.
- `raep-server/src/server.rs::hello` copies config.server_version into Hello;
  the default in `config.rs` is the library version. RFC §3
  distinguishes it from wire 2.0. Advertise the North implementation version
  with a public boot label as build metadata, never a secret. Match the
  expected product, supported version and exact boot label through
  `raep-client` handshake. This field is self-asserted, not a signature.
- `raep-server/src/request_policy.rs` checks Discover on Server with no
  operation. `reads.rs::discover` also calls AgentDiscovery and separately
  authorizes each operation descriptor. Require a correlated Discovery with
  the exact stable North agent ID, not any singleton or display name, and no
  operation descriptors for this principal. Never encode boot in AgentId:
  that identity participates in durable request keys. Close the connection.

`wire/access.rs` selects an owner or a separate tenant-qualified probe
principal; it rejects credential collisions. The official WebSocket binding
reauthenticates on reconnect, and the adapter refuses credential refresh.
The accepting probe principal has permission only for unqualified Discover
on Server, with a public AgentDescriptor. Host::check remains owner-only. A leaked probe token can still disclose public
discovery and consume connection capacity during that boot; bound connections,
frame sizes and total probe time. Redact token and record from diagnostics.

Report success only after the final recheck. Use stable machine-readable
status and exit zero on success; nonzero with distinct sanitized reasons
for inactive, invalid metadata, changed instance, authentication denied,
wrong application, protocol failure or timeout. No claim about inference,
provider availability, durable recovery or future readiness.

## Required real-process evidence before adoption

- Start from an empty private directory using the actual CLI and daemon.
  Observe ready, duplicate launch refusal without metadata damage, graceful
  foreground interrupt and termination, then restart with a fresh identity.
  Assert stdout, stderr redaction and exit codes. No session, provider send
  or execution record from any probe.
- Kill the supervised child, reuse its port with a sentinel and leave stale
  metadata. Require no dial without contention. Reject a record naming a live
  unrelated PID, remote address, symlinked parent/leaf, hard link, FIFO,
  unsafe permissions or truncated bytes. No signals to unrelated processes.
- Under controlled contention race replacement before dial and during
  discovery. Test HTTP 200, wrong RAEP peer, previous boot, wrong agent,
  denied token, stalled peer and restart between handshake and recheck.
  A sentinel must never see an owner secret. Exercise discovery credentials
  directly against real RAEP: reject session creation, attach, observe,
  invocation, control and privilege-changing refresh. Verify owner behavior
  independently. Run under the declared MSRV and supported Linux filesystem.

## Implemented witness and remaining limits

After `cargo build --workspace --locked`, run `python3 tests/local_service.py`
on Linux. The real CLI/daemon verify authenticated status, owner/probe
separation, wrong boot, duplicate refusal, graceful SIGTERM, fresh identity
and token on restart, refusal of the old token, stale record without dialing,
invalidation on failed startup, symlink/unsafe mode denial, and a stalled
local listener that receives the probe token but neither owner nor provider
credential. One separate owner prompt reaches the local provider; status
probes and the new boot do not repeat it. The normal verifier requires this.
A held lock alone is not readiness. No claim of liveness against a hostile
same-user filesystem, of automatic service management, or of recovery of
previous RAEP bindings across boot. Replacement during a successful discovery
exchange and distribution beyond Linux remain outside this witness.
