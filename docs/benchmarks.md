# Block 5 Reproducible Benchmarks and Soak Measurements (W17)

This report records reproducible, provider-independent measurements collected
for Block 5 across the aligned five-repository graph. External LLM latency is
excluded from every benchmark: RAEP uses its Criterion suite (`raep-benches`),
and North uses a deterministic in-process `FastModel` fixture in release mode.

## Environment and revision graph

| Item | Value |
|---|---|
| OS / Kernel | Linux `6.12.117+deb13-amd64` (Debian 13) |
| CPU | AMD Ryzen 5 5500U with Radeon Graphics (12 logical CPUs) |
| Memory | 17 GiB RAM |
| Toolchains | `rustc 1.100.1 (20ddd0171 2026-11-25)` (release benchmarks), `rustc 1.94.0 (4a4ef493e 2026-03-02)` (MSRV checks) |
| Norte | `95bfe9b5372b59f4d1dd6dadec898fbe987f56bd` |
| ICR | `76ddc5d3b00b5104485d37567eaef8adf52c8ae5` |
| RAEP | `7cd44fcd61a0c5eef5947d3859ceac7e2beec274` |
| North base | `cd5969b3a599f9a499dcdb6da9df59942a39bf35` (PR branch `feat/block5-integral-verification`) |
| NorthExtensions | PR #40 (`eb22dafd6c92cb1299d09d54af3053405e893269`, branch `feat/block5-alignment-and-verification`) |

## Reproduction commands

```sh
# RAEP Criterion suite (on RAEP @ 7cd44fcd)
cargo bench --locked --manifest-path benches/Cargo.toml

# North release admission/storage/daemon WS benchmarks
cargo test --release --locked -p north-daemon --test bench_block5 -- --ignored --nocapture

# North prolonged longitudinal reclamation soak (1500 cycles per backend)
NORTH_SOAK_CYCLES=1500 cargo test --release --locked -p north-store-memory \
  --test soak_bounded soak_prolonged_rss_stability -- --ignored --nocapture
```

## RAEP Criterion benchmarks (`7cd44fcd`)

Measured with Criterion (10 samples, 500 ms warm-up, median point estimate
reported between 95% confidence bounds).

| Benchmark | Mean / median | Bounds | Throughput |
|---|---|---|---|
| `v2/codec/encode_5000` | `7.52 ms` | `[7.15 ms, 7.87 ms]` | `253.47 MiB/s` |
| `v2/codec/decode_5000` | `21.22 ms` | `[20.44 ms, 22.05 ms]` | `89.82 MiB/s` |
| `v2/validation/valid` | `140.45 ns` | `[136.72 ns, 147.25 ns]` | — |
| `v2/validation/invalid` | `156.03 ns` | `[135.38 ns, 171.06 ns]` | — |
| `v2/sequencing/1000` | `605.60 ns` | `[581.95 ns, 646.12 ns]` | `1.65 Gelem/s` |
| `v2/sequencing/10000` | `6.37 µs` | `[5.91 µs, 6.58 µs]` | `1.57 Gelem/s` |
| `v2/sequencing/100000` | `66.30 µs` | `[63.09 µs, 69.32 µs]` | `1.51 Gelem/s` |
| `v2/publication/100` | `256.75 µs` | `[253.76 µs, 261.49 µs]` | `389.49 Kelem/s` |
| `v2/publication/1000` | `2.22 ms` | `[2.21 ms, 2.24 ms]` | `450.20 Kelem/s` |
| `v2/publication/10000` | `27.19 ms` | `[25.98 ms, 28.74 ms]` | `367.81 Kelem/s` |
| `v2/replay/100` | `34.64 µs` | `[31.75 µs, 37.90 µs]` | `2.89 Melem/s` |
| `v2/replay/1000` | `443.68 µs` | `[386.23 µs, 474.69 µs]` | `2.25 Melem/s` |
| `v2/replay/10000` | `13.07 ms` | `[12.61 ms, 14.09 ms]` | `764.88 Kelem/s` |
| `v2/admission/canonical_receipt` | `2.38 µs` | `[1.66 µs, 2.96 µs]` | — |
| `v2/admission/in_flight` | `490.98 ns` | `[435.20 ns, 533.13 ns]` | — |
| `v2/admission/conflict` | `453.26 ns` | `[448.02 ns, 457.75 ns]` | — |
| `v2/admission/replayed` | `628.54 ns` | `[580.42 ns, 673.35 ns]` | — |
| `v2/client/accept_confirm_1000` | `3.02 ms` | `[2.48 ms, 3.75 ms]` | `331.68 Kelem/s` |
| `v2/memory_journal/recover_5000/1_readers` | `37.00 ms` | `[34.17 ms, 39.75 ms]` | `135.12 Kelem/s` |
| `v2/memory_journal/recover_5000/4_readers` | `134.27 ms` | `[127.65 ms, 143.53 ms]` | `148.96 Kelem/s` |
| `v2/memory_journal/recover_5000/16_readers` | `479.00 ms` | `[416.45 ms, 538.81 ms]` | `167.02 Kelem/s` |
| `v2/memory_journal/append_retained_256` | `4.87 µs` | `[4.82 µs, 4.96 µs]` | — |
| `v2/memory_journal/mixed_4_writes/1_sessions/1_reads` | `380.53 µs` | `[362.62 µs, 405.94 µs]` | — |
| `v2/memory_journal/mixed_4_writes/1_sessions/4_reads` | `1.42 ms` | `[1.36 ms, 1.49 ms]` | — |
| `v2/memory_journal/mixed_4_writes/1_sessions/16_reads` | `5.62 ms` | `[5.40 ms, 6.06 ms]` | — |
| `v2/memory_journal/mixed_4_writes/8_sessions/1_reads` | `489.23 µs` | `[430.27 µs, 533.44 µs]` | — |
| `v2/memory_journal/mixed_4_writes/8_sessions/4_reads` | `2.09 ms` | `[2.01 ms, 2.23 ms]` | — |
| `v2/memory_journal/mixed_4_writes/8_sessions/16_reads` | `9.58 ms` | `[8.11 ms, 11.69 ms]` | — |
| `v2/memory_journal/mixed_4_writes/32_sessions/1_reads` | `2.35 ms` | `[1.99 ms, 2.72 ms]` | — |
| `v2/memory_journal/mixed_4_writes/32_sessions/4_reads` | `5.53 ms` | `[5.39 ms, 5.75 ms]` | — |
| `v2/memory_journal/mixed_4_writes/32_sessions/16_reads` | `22.49 ms` | `[21.20 ms, 24.08 ms]` | — |
| `v2/websocket_loopback/discover_round_trip` | `180.54 µs` | `[176.32 µs, 188.17 µs]` | — |
| `v2/websocket_loopback/submit_stream_ack` | `43.30 ms` | `[42.98 ms, 43.60 ms]` | — |
| `v2/websocket_loopback/fanout_1_observer` | `46.70 ms` | `[45.72 ms, 47.84 ms]` | — |
| `v2/websocket_loopback/fanout_4_observers` | `46.03 ms` | `[45.12 ms, 47.10 ms]` | — |
| `v2/websocket_loopback/fanout_16_observers` | `46.88 ms` | `[44.96 ms, 48.62 ms]` | — |
| `v2/websocket_loopback/concurrent_8_sessions` | `50.80 ms` | `[49.87 ms, 51.89 ms]` | — |
| `v2/supplement/assembly/utf8_16_deltas` | `3.30 µs` | `[3.02 µs, 3.63 µs]` | `4.63 GiB/s` |
| `v2/supplement/assembly/utf8_1024_deltas` | `67.23 µs` | `[66.16 µs, 68.32 µs]` | `232.43 MiB/s` |
| `v2/supplement/backpressure/window_1` | `1.18 ms` | `[1.04 ms, 1.34 ms]` | `869.04 Kelem/s` |
| `v2/supplement/backpressure/window_64` | `1.35 ms` | `[1.06 ms, 1.66 ms]` | `760.14 Kelem/s` |
| `v2/supplement/framing/ws_text_roundtrip` | `6.22 µs` | `[5.88 µs, 6.79 µs]` | `160.85 Kelem/s` |
| `v2/supplement/framing/sse_record_roundtrip` | `4.75 µs` | `[4.43 µs, 5.30 µs]` | `210.69 Kelem/s` |

## North release benchmarks (`bench_block5`)

Each benchmark performs 16 warm-up iterations and 64 measured iterations in
release mode, reporting the cold first iteration separately.

| Benchmark | Samples | Cold | p50 | p95 | p99 | Rate | RSS |
|---|---|---|---|---|---|---|---|
| `memory_admit_settle` | 64 | `129 µs` | `20 µs` | `31 µs` | `41 µs` | `52,459 ops/s` | `6,940 KiB` |
| `persistent_memory_admit_settle` | 64 | `267 µs` | `182 µs` | `227 µs` | `262 µs` | `5,300 ops/s` | `7,548 KiB` |
| `daemon_ws_submit_stream_terminal` | 64 | `42,939 µs` | `44,032 µs` | `44,385 µs` | `48,017 µs` | `23 ops/s` | `11,876 KiB` |

Notes:

- `memory_admit_settle` and `persistent_memory_admit_settle` measure pure
  North supervisor admission, execution, observation, settlement, and periodic
  longitudinal reclamation (every 16 iterations).
- `daemon_ws_submit_stream_terminal` includes RAEP WebSocket framing,
  authentication, loopback TCP transport, confirmation, and cumulative ACK.
  Its `~44.0 ms` p50 matches RAEP's own standalone
  `v2/websocket_loopback/submit_stream_ack` (`43.3 ms`), showing that North's
  admission/storage overhead (`20 µs` on `Memory`, `182 µs` on
  `PersistentMemory`) is negligible compared to the loopback WebSocket stream
  round-trip (Nagle/TCP delayed-ACK cadence).
- Earlier unacknowledged runs of `daemon_ws_submit_stream_terminal` timed out
  because the benchmark discarded events arriving before `Response::Accepted`
  and omitted `client.acknowledge_confirmed(0)`. Both defects were fixed in
  the benchmark harness before collecting the final row above.

## Prolonged longitudinal reclamation soak (`soak_prolonged_rss_stability`)

Each backend executes `1,500` full lifecycle cycles (`create` session, admit +
settle sessioned execution, `close` session, admit + settle sessionless
execution, periodic `reclaim_eligible` every 8 cycles — 3,000 executions and
1,500 sessions per backend).

| Backend | Cycles | Elapsed | RSS start | RSS mid | RSS end | RSS delta | Disk footprint |
|---|---|---|---|---|---|---|---|
| `Memory` | 1,500 | `0.064 s` | `3,836 KiB` | `4,452 KiB` | `4,604 KiB` | `+768 KiB` | n/a |
| `PersistentMemory` | 1,500 | `95.169 s` | `4,436 KiB` | `4,828 KiB` | `5,144 KiB` | `+708 KiB` | `9,402 bytes` |

Both backends remain flat in RSS (`< 1 MiB` delta across 1,500 cycles, well
inside the 64 MiB ceiling), and `PersistentMemory` compacts WAL/checkpoint
state down to `9,402 bytes` on disk.

## Limitations

- Measurements are single-host Linux loopback figures and do not include live
  provider network latency, TLS termination, or multi-node storage engines.
- SQLite (`north-store-sql`) was intentionally left untouched and unbenchmarked
  in this Block 5 pass.
