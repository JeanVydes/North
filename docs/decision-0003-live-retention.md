# Decisión 0003: a clean observer within a live retention window

**Status: implemented witness for a live window, not closure of W13.**
Based on North `f3519caac4b629a48d34501d015effa7bb07a8c2` and RAEP
`b086a9bd4074fc854b6373781d1b818ea224f4bb`, wire 2.0. No change to the
product interface, protocol, or retention policy.

## Claim

Given one live daemon, an authorized new process with **no** delivery state
can observe an existing open session from origin if its whole bounded prefix
is still retained. If the prefix is lost, that same operation must report a
gap, not a successful empty result or a partial history. This is observation,
not controller acquisition, continuation of inference, or durable recovery.

## First discriminating experiment

Use one isolated production `northd`, official WebSocket endpoints and the
controlled streaming provider from `tests/first_inference.py`. Reuse the
normal SDK path and private temporary store. Use a short, fixed UTF-8 stream
with more than one fragment, bounded below both replay limits. Hold daemon
identity constant; join each child before launching the next. Bound waits,
record exact revisions, OS, commands and counts, and tear down on failure.
Use only RAEP's public `Client`, `Carrier`, types and `MessageAssembler`.

The smallest fixture is a single integration test executable re-entered in
three separate child processes, each with a new client ID, socket and empty
state directory. No new installed client or alternate protocol. Give B and C
only the endpoint, independently provided credential and session ID; no shared
files, DB, frame IDs, expected text, stream, checkpoint or assembler. The
parent alone holds the bounded comparison oracle. No provider key in clients.
Record typed observations before application, but confirm only after success.

1. **Producer A.** Discover the offered agent. Attach Create/AcquireController,
   no cursor. Submit one text. Match Accepted by frame correlation even if
   observations race it. Observe the exact execution through a completed
   terminal, applying every contiguous item, including non-message events.
   Preserve the ordered authorized event envelopes for the parent. Confirm
   locally, deliberately send **no ACK** in this fixture. Send Detach, require
   its correlated Detached for the actual attachment, shut down and exit.
   Check one provider call. Do not leave a hidden consumer holding retention.
2. **New observer B.** Authenticate and negotiate again. Verify no binding or
   cursor. Attach Existing/Observe with a fresh invocation and absent
   `after`. Require a correlated Attached for that session in observer mode.
   Start assembly at origin, not at the reported high-water mark. Require a
   contiguous sequence from 1, one execution, complete message, successful
   settlement and a fully applied prefix through the advertised boundary.
   In this quiescent fixture the terminal is exactly at that boundary.
   Confirm in order, ACK the applied terminal once, then send Detach and
   await the matching Detached before shutdown. After complete application,
   the reference WebSocket reader may emit one no-gap Forbidden interruption
   on that exact binding while Detach is in progress: the competing pull sees
   the binding removed before the server publishes Detached. Require the
   correlated Detached anyway, and reject all other interruptions.
   Compare A and B's ordered visible event envelopes, including stream,
   sequence, event ID, execution, UTF-8 content and terminal; do not compare
   connection or attachment IDs as if they were replayed. The fixture uses
   only lifecycle and public text events visible to both roles. No new
   provider call. No Submit, takeover, Cancel or Close by B.
3. **New observer C.** Same inputs as B, new process and no cursor. The sole
   reader B has released the whole prefix. Require a correlated rejection
   carrying standard `ReplayUnavailable`, `Delivery::ReplayExpired` from
   origin, no attachment and no cursor. Parent verifies a gap for A's stream,
   absent earliest retained position and high-water equal to A's terminal.
   No successful output, ACK, fallback Create, Submit, implicit retry or
   polling. Assert exactly one provider request in total and clean shutdown.
   An auth failure, closed session, timeout or other rejection fails the test.

An explicit negative authentication control must not leak the projection or
gap. No artificial sleep, manual deletion, synthetic checkpoint, second
journal, private server callback or client-side DB inspection is evidence.

## Product boundary

The existing `north prompt` is one-shot: `crates/north-cli/src/exchange.rs`
ACKs the terminal and requests Close. Do not weaken it or add a test-only CLI
flag. **Close** ends session admission; **Detach** releases that binding only;
disconnect is not application confirmation. A closed session is not a
retention-gap fixture. The experiment intentionally leaves an open session
in a disposable daemon. Do not repeat that pattern unboundedly in production.

If exposing the witness as CLI functionality, add only an explicit bounded
read of an existing session through the same exchange module. Use
`AttachAccess::Observe`, consume by official delivery and assembly rules,
never submit or assume control. Validate exact target and role; the
registration high-water is a finite read ceiling, not an applied cursor.
Require complete projections or explicitly signal incompleteness. Do not
use the single-execution presenter on arbitrary interleaved histories.
Map a gap to nonzero status and a safe diagnostic; a valid empty new stream
is not proof of recovered history. A test peer alone is not CLI acceptance.

## Source constraints and remaining evidence

- RAEP RFC §§4, 11–12; `raep-server/src/attach.rs` and `delivery.rs`:
  bind validates retention before installing authority. No attachment means
  no Resource or Invoke on the rejected binding. Neither gap bound is a
  replacement cursor; zero is never encoded as a wire sequence.
- `raep-core/src/replay/consumer.rs`: removing the last unacknowledged
  reader retains the window; the sole ACK evicts through its floor. This
  is reference implementation policy, not a portable guarantee. Hard event
  and byte limits can independently evict. WebSocket admission ordering in
  `raep-http/src/websocket/admission.rs` places Detach behind ACK handling;
  ACK has no success response. C, not a completed socket write, checks loss.
- `raep-client/src/receive.rs`: a rejected Attach can carry both correlated
  rejection and expired delivery. Inspect both before flattening errors.
  It is not necessarily an interruption of an existing attachment.
  `recovery.rs` reconnect reuses a confirmed cursor, not a fresh client.
- North `store/records.rs` and `wire/observe.rs` (daemon): a host observation
  can produce several frames. A durable host row count, text fragment or
  execution snapshot is not a replay position or canonical conversation.
  Post-gap reconstruction would require an authorized coherent projection
  and verified stream boundary without incomplete messages or a genuinely
  new stream. Neither is established here.
- W13 remains open for restart, durable journal/fence and recovery under
  concurrent mutations, as well as positive post-eviction reconstruction.
  The existing `ack_boundary` test covers the 8/6 case, not this experiment.

## Reproduce the witness

Run `cargo build --workspace --locked`, then
`python3 tests/first_inference.py --status-peer --recovery-peer`.
The full `sh scripts/verify.sh` requires it. The fixture runs the three
roles sequentially in separate processes, plus two failed WebSocket
upgrades with an invalid bearer (before the authorized replay and after
reclamation). Each starts from an empty working directory. The independent Python
oracle compares all seven ordered typed event records and matches the
rejected stream and high-water to the original boundary. Each Rust peer
uses RAEP's assembler, exact application confirmation and correlation. The
typed record is a fixture observation of the full event, not a claim that
serialized carrier bytes are identical. Recovery roles receive neither the provider
credential nor the database path, and do not inspect it. This is not
filesystem isolation between processes running as the same OS user. The oracle observes one
provider request for the scenario and zero requests from observers.

This verifies live retention and honest rejection after reclamation on a
Linux host with the reference WebSocket server and deterministic SSE peer.
It neither advertises durable RAEP recovery nor proves restart or restored
continuity after a gap.
