# Decision 0005 (draft): authority at admission versus authority at effect

**Proposed W10 contract; limited test evidence below.** The first witness
exercises one standard RAEP Cancel against one North execution. It is not authorization
to expose protected Respond, a substitute for the W12 interaction or write
witnesses, or a claim about durable replay. See [mandate §§27, 30–33, 48–49,
60 and 96](mandate/00-fundacion.md), [Rust and storage rules](mandate/01-rust-y-storage.md),
[generic contracts](mandate/02-generics.md), [A4](../ARCHITECTURE.md) and
[W10–W13](acceptance.md). MUST below describes the proposed contract.

## Separate three decisions

1. **Protocol admission:** was this precise request admitted under the
   authority of a controller? Only RAEP owns attachment identity, generation,
   connection, expiry and session ordering. A successful earlier authorization
   query is not admission. Neither is possession of an ID or context.
2. **Host mutation:** does the authenticated principal still have the host
   grant for this exact scope, operation and execution, and is the requested
   transition legal at the current revision? North owns this decision. A
   protocol reservation cannot write state, confer a new grant or be reused
   to authenticate a later request.
3. **Outcome:** did the transition commit, did a worker receive a signal,
   and what is known about the provider? These are different facts. A lost
   response or unsuccessful protocol settlement cannot undo a committed
   transition or justify repeating uncertain provider I/O.

**Proposed rule for Cancel only:** an admitted request may finish after a
controller replacement. If replacement wins before admission, the old
binding cannot initiate cancellation, even if both controllers have the same
principal. A later takeover neither transfers a pending request to a different
target nor retroactively revokes it. North may still deny that request at the
host boundary. This is **not** a claim that the initiating controller remains
current when North commits. No retained blanket write capability, delayed
approval or recovery-generated fresh grant is allowed.

## Evidence at the selected RAEP revision

Source paths below refer to [RAEP b086a9bd4074fc854b6373781d1b818ea224f4bb](https://github.com/JeanVydes/RAEP/tree/b086a9bd4074fc854b6373781d1b818ea224f4bb),
not the latest development branch. The RFC requires control for cancellation
and verification of subresource binding (rfc.md:113–132); §12 separately
requires atomic ownership fencing for durable mutations.

- In raep-server/src, request_policy.rs:95–116 selects the actual execution
  and controller requirement. dispatch.rs:168–185 authorizes, checks binding
  and mode, awaits membership, and checks connection and mode again.
- reservation.rs:91–115 checks connection and exact generation/mode under
  the session delivery permit, also used for replacement (attach.rs:57–62).
  The successful volatile admission (reservation.rs:207–254) orders Cancel
  against replacement. A replay, conflict or rejected reservation is **not**
  permission for another host mutation. Durable admission instead uses
  journal reservation under a storage fence (reservation.rs:162–198).
- **Do not generalize that permit.** Explicit detach (attach.rs:183–206)
  and connection release (server.rs:140–165) are not serialized by the same
  permit through reservation. A connection/time check and a generation
  lookup are not one atomic host grant. Detach, release or expiry can
  intervene after checking but before the receipt is recorded. Until an
  ordering guarantee is demonstrated, this interval is an open test case,
  not proof of current authority at reservation or at host commit.
- bound.rs:86–116 can return a retained response without running the
  handler. Fresh dispatch executes after the reservation permit has gone
  out of scope. reservation/settlement.rs:24–31,70–98 checks epoch and
  fenced journal settlement **after** host execution. Failure there does
  not prove that execution was prevented.
- raep-ports/src/runtime.rs:25–62 exposes negotiated capabilities, key,
  principal, invocation and fingerprint, not live authority over the
  original attachment. A handler cannot distinguish by these inputs alone
  whether a takeover completed since admission. A test constructing a
  context directly cannot prove RAEP ordering.

## North's linearization point

Use the existing Host cancellation path in crates/north-daemon/src/wire/host.rs
and the supervisor in crates/north-daemon/src/supervisor.rs. Check the
authenticated owner and exact execution resource, never a session or owner
asserted by the payload. Keep session membership immutable and reject
unrelated targets at the actual bound dispatch. Never authorize by matching
only the principal or by an earlier discovery result.

The host linearizes cancellation at the **winning revision-checked transition**
on the scoped execution. A terminal or already cancelling target admits no
second transition. An already settled success must not be rewritten. If
cancellation wins before dispatch, no provider call may start. After durable
Start, the cancellation signal requests cessation only; a known result is
retained and an uncertain external result remains indeterminate. No success
may be published on an ambiguous commit. The worker and settlement remain
supervised independently of the connection.

The current configured owner check is **not** live revocation. The smallest
future revocation experiment must order a host grant change and transition
through the same authoritative per-scope mutation boundary. Bind the expected
grant generation to a trusted admission, never to a payload or an unverified
current grant sampled after waiting. If a grant is revoked and reissued,
older queued work must not acquire the new generation. Deny unproven,
expired or stale grants, including on retry. Validate the expected grant,
owner, resource, current revision and any required writer fence together
with the mutation. A separate read followed by an unconditional write is
insufficient. No protocol or global lock may span provider I/O, persistence
waits or arbitrary callbacks. Bound queue lifetime and discard unadmitted
work when its authority expires. Revocation before that boundary denies
mutation; revocation after it cannot erase a receipt. Reauthorize disclosure
of retained results and subsequent observations independently.

## First discriminator, then adversarial windows

Use real dispatcher and runtime paths with a controlled provider held at a
barrier. Record host entries, execution revisions, terminal observations,
provider calls and durable disposition. Use synchronization, controlled time
and bounded joins, not sleeps. Do not change RAEP or its pin to start.

**First pair:** hold Cancel while the real resource membership check is
pending, then replace the controller from a second connection of the same
owner before releasing the check. Require rejection, zero cancellation
handler entries and unchanged revision. In a separate run hold the handler
*after* successful RAEP reservation but *before* the host transition. Complete
the replacement while paused. With the same active host grant, release the
handler and require one cancellation transition, no second provider attempt
and no second mutation on retransmission. Verify old-binding denial and
authorized replay separately. A test-only gate may delay a real callback;
it must not supply a forged principal or perform an alternate mutation.

| Further controlled window | Required discriminator |
|---|---|
| Detach, disconnect, expired connection or wrong attachment generation before the final authority check | Reject the stale binding; no host mutation. Exercise same-owner replacement as well as independent connections. |
| Detach/release/expiry between authority check and reservation | Capture actual order. Do not claim current-at-reservation fencing from a precheck. If unobservable through public adapters, isolate the remaining proof upstream. |
| Grant revoked while an admitted operation waits, including revoke then regrant | No mutation under old generation. A separately authorized request can proceed. A revoke after commit cannot reverse it. |
| Session epoch changes or storage fence is lost before a fenced mutation | Old writer cannot commit; losing the fence after a previous commit must not cause repetition. A late settlement error alone is insufficient. Test only with a genuinely fenced adapter. |
| Same key and exact payload concurrently, then changed fingerprint | At most one mutation; in-flight or retained receipt for the exact duplicate; conflict for changed semantics. Do not equate a fresh invocation ID with a replay. |
| Cancel versus Start, confirmed terminal, lost provider confirmation and shutdown | One terminal, one accounting result; distinguish proven no-send, confirmed outcome and uncertain I/O. No automatic resend or claim that external activity stopped. |

## Protected Respond remains fail closed

A pending interaction requiring a **live** controller at host acceptance
cannot inherit Cancel's admission-time rule. Keep unsupported paths closed,
including any fallback lacking evidence. W10 and the protected interaction
portion of W12 remain open. For a real witness require a bounded pending
challenge with exact owner, audience, session, interaction, answer binding,
operation identity and deadline, consumed once, with no resurrection on
disconnect or replay.

[RAEP PR #3 at 7416b363](https://github.com/JeanVydes/RAEP/tree/7416b363da6e7f50264d3dee6cb5f8e86b0b512a)
is evidence, **not a selected dependency**. The controller callback in
raep-ports/src/runtime/controller.rs:73–126 and
raep-server/src/reservation/controller.rs:90–125 offers one local decision
during a live response callback. Its generation, epoch, local fence, connection
and sampled expiry checks do not order arbitrary Invoke, durable host writes
or remote effects. A candidate integration must first reserve the exact
pending challenge under a narrow host guard, check policy, consume the
one-shot decision while the callback is live, recheck the host deadline after
waiting, then make the infallible local transition or discard. Release the
guard before external work; separately fence durable settlement. Never use
an inspection such as is_current as the admission primitive.

Require barriers showing stale response rejection and legitimate earlier
admission, one winner across concurrent attempts, rejection after callback
completion, and no duplicate effect after lost settlement. If a required
ordering cannot be obtained from the pinned public interface, document the
minimal failing trace and pursue an independent upstream decision under its
own governance. Nothing here requires a protocol redesign, immediate pin
change, upstream merge or release.

## Evidence from the volatile dispatcher

Reproduce on Linux with
`cargo test --locked -p north-daemon --bin northd wire::authority::`.
The fixture authenticates and negotiates two independent connections of the
same principal through the pinned RAEP dispatcher. Both branches use the
real Host, Supervisor and SQLite, holding one SDK request at a loopback
provider. Test-only wrappers pause the existing membership or Cancel call;
they do not obtain authority or perform the mutation.

- Takeover after the membership check but before final reservation defeats
  the original Cancel: Forbidden, no handler call and unchanged active
  revision. The replacement can admit the exact key.
- Takeover after the reservation and before the host mutation demotes the
  original controller but leaves its admitted Cancel valid. The replacement
  sees a conflict while that same key is in flight. After settlement an
  authorized replay returns the same cancellation receipt without another
  handler call; the stale binding is still forbidden in either branch.

The host records one cancellation transition and one terminal observation.
Because a provider request had begun, the terminal is Indeterminate, not a
claim that the external effect stopped. The witnesses run below the socket
carrier and do not cover live grant revocation, timeout/detach during
reservation, durable writer fencing or protected Respond. W10 is open.
