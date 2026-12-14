# North Memory store

This adapter implements the public asynchronous North Store contract. It is
volatile: neither receipts nor execution state survive destruction of the
instance or process. An instance is not cloneable and can be moved into one
supervisor. An embedding host using a shared wrapper must exclude concurrent
recovery and live work; this store does not provide a distributed lease.

The store retains at most 128 sessions and 128 executions, including closed
and terminal records. Each execution retains at most 256 native inference
events and 256 KiB of encoded event history. Each event is limited to 96 KiB
and 64 JSON container levels. The latest usage also has a separate copy in
the snapshot, bounded by its source event. Admission does not evict anything:
exhaustion rejects fresh work but permits exact receipt replay.
Lifecycle observations do not consume the native event or byte budget.
Reclamation is whole-instance destruction; the current Store port does not
describe retained gaps or a safe receipt expiry policy.

Admission, closure, snapshot changes and observation publication share one
short in-process critical section. The bounded vectors use exact typed,
case-sensitive identities and have finite traversal. The adapter validates
and normalizes native payloads before retaining them; encoded budgets are
not precise process heap limits. The formatter caps encoded nesting before
visiting children and rejects raw fragments that bypass that check. These
limits do not bound an input already
allocated by an embedding host, its destruction, or temporary allocations
inside an SDK serializer. Memory does not expose a wire decoder.

Run the shared semantic contract and adapter capacity witnesses with:

```sh
cargo test --locked -p north-store-memory
```

This standalone adapter does not change daemon composition, add a second
runtime, stabilize the asynchronous contract, or establish durable SQL
conformance.
