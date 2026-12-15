# Decision 0001: first executable slice

Status: proposed for independent recheck. Owns only the first inference slice and RFC boundary. Later protected interactions and restart replay remain gates, not successful-looking stubs.

**Dependence direction.** Three packages: north-runtime (domain and substitute ports), north-daemon (composition and adapters), north (CLI). CLI communication receives the official RAEP ClientSession/Carrier types; only binary composition constructs RAEP Endpoint and carrier, filesystem metadata for local service discovery, and owned process state. Structural lint/manifest check prevents a CLI link to runtime/daemon/store. Runtime has no RAEP, concrete store, SDK transport or Serde edges; its initial embedded request/observation model admits textual input and a bounded typed observation, not a new general message/wire/SDK. A configured SDK binding uses the actual SDK model input/result types privately in the adapter.

**Single executable path.** Start a foreground daemon using typed config and an owner-private state directory. The first witness requires an explicit origin; a persistent private instance locator and richer local service management remain W15. Authenticate explicit loopback bearer; use one official supported carrier (WebSocket), normal RAEP AgentDiscovery and SessionAccess, ExecutionControl::submit and ExecutionObservationPort. One honest server descriptor for the service, not a built-in agent strategy. A profile contains one authorized binding; the authenticated owner and configured binding are checked on every admission. CLI opens official session, creates/attaches, submits one typed text, observes streaming and terminal, separates stdout/stderr, and stops its own instance or foreground daemon via normal process shutdown. Unsupported frames/roles/parts return typed errors; neither policy nor execution loop follows tool calls. No side-channel execution/data API and no global lock across provider I/O.

**Durability from first external send.** Open a minimal SQLite adapter only in composition with typed storage API and transactions for scope, request fingerprint, receipt, effect intent, state and progress sequence. Exercise the volatile Memory adapter through the same public contract. Runtime's port semantics and ordinary test scenarios identical. Reserve intent durably before sending; receipt on identical replay, conflict on changed request. A typed terminal update precedes successful observation; if terminal persist fails report backend/indeterminate, never success. RAEP wire delivery journal can be volatile in this slice, does not claim durable reconnect after restart; use official journal and bounded live observation. No automatic resend of unresolved intents. On reopening, validate and quarantine only scoped incoherent states, cap work and mark uncertain intents without sending. No open connection is owned or required by an execution. Do not run untracked background tasks. If proper durable storage cannot be completed first, do not enable provider sends; never create an undurable shipping shortcut.

**ICR real in the first slice.** Pin ICR 5d4c7980015c3b5730c408bcea0feebfc9ebddf2 and Norte packages =0.1.0 with a transparent override of ICR's original Git source to the published registry packages. Import native types directly, no serialization roundtrip. Mode is either configured explicit binding (does not call ICR) or ICR-backed selection with explicit offering, surface, operation, conditions, as_of and trusted local registry/revision binding. Validate actual selection and required capability with SDK and host; do not construct endpoints or auth from provenance, accept unresolved required conditions or infer grant. An integration fixture must demonstrate success through normal daemon with a real accepted dataset and a differing resolution that refuses before first send. A host-custom endpoint/provider profile remains valid through explicit binding. Verify both via final resolved Cargo graph, not only scratch ICR proof.

**Cancellation and lifetime.** Cancel records a request under scoped authority, and only the single supervisor commits settlement. Admission closes on shutdown, then cancel/join and report durable unsettled effect categorically within one absolute deadline. After Finish keep reading metadata/usage/continuity through SDK's stream finality; no inference claim without output from the actual production adapter. Test bounded inputs, output/queue/deadline, no request reaching provider on rejected commit/authority/ICR disposition, true successful SSE through the published SDK with a locally controlled provider, and reliable stop. A live provider run is distinct; only approved credentials and a costed scenario, never CI.

**External ambiguities.** Protected controller responses remain disabled; no workaround in North, no PR #3 merge assumption. CLI new-device has no durable promise until W13; do not infer a cursor after gaps. These are final candidate gates, not prerequisites to a scoped inference witness, and not relabeled out of scope.

## Transitions and acceptance checks for the first slice

| Precondition and event | Authoritative commit | Observed evidence |
|---|---|---|
| Valid authentication, scope, binding, and budget; new key | Insert the receipt and revisioned `Admitted` state and reserve bounded capacity. | One ID and one reservation, without intent to send. Rejection leaves no execution and makes no call. |
| Same key and fingerprint | Reauthorize access to the receipt and return it unchanged without reserving again. | An owner whose access has been revoked cannot see the receipt. A different fingerprint yields a conflict and leaves the counter unchanged. |
| `Admitted` with dispatch authorized | Compare and swap to `Active` and persist the intent before a single attempt with no transport retry. | A failed commit or earlier cancellation produces zero calls. Execution does not require an observer. |
| Cancellation before dispatch | Compare and swap to terminal `Cancelled` with evidence that nothing was sent. | The operation never starts once cancellation wins. |
| Active or cancelling with a confirmed result | Settle once, retaining partial or known data and a verifiable outcome. A cancellation request does not erase the result. | A deterministic race produces exactly one terminal outcome and accounts for it once. |
| Active with confirmation lost after possible I/O | Compare and swap to an indeterminate outcome and retain available evidence. Reopen without resending. | Failures before and after sending yield the appropriate outcome class without assuming success or failure. |
| Terminal state or stale revision | No mutation. | Reopening, takeover, and late competing updates cannot overwrite the result. |

The first slice uses standard Submit in a verified session. It does not expose
mutating Invoke or protected Respond, and it does not advertise DurableRecovery.
A session is optional for embedded consumers. Verify dependency boundaries
through imports and Cargo. W13 also requires a test with eight positions
received and six applied: ACK ≤ 6, and reconnect only with safe assembly or
explicit discontinuity. Unaffected scopes continue to make progress when another
scope is quarantined. Validate the durable format at startup and reject incompatible or
partially initialized state without converting it. A reusable contract
checks integrity, bounded growth, concurrent readers, ownership, and shutdown
without holding a domain lock.
