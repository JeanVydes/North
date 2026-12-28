# Block 5 Integral Verification Matrix

Block 5 is the cross-repository verification and stabilization pass across the
aligned five-repository North ecosystem. Per scope, **Publication (Front 10)**
is intentionally excluded: no releases, tags, version bumps, `cargo publish`,
or `npm publish` were performed.

## Aligned five-repository revision graph

| Repository | Revision | Role / notes |
|---|---|---|
| Norte | `95bfe9b5372b59f4d1dd6dadec898fbe987f56bd` | Read-only verified; owns `norte-otel` telemetry |
| ICR | `76ddc5d3b00b5104485d37567eaef8adf52c8ae5` | Read-only verified |
| RAEP | `7cd44fcd61a0c5eef5947d3859ceac7e2beec274` | Read-only verified and Criterion-benchmarked |
| North | Base `cd5969b3a599f9a499dcdb6da9df59942a39bf35` | PR branch `feat/block5-integral-verification` (`crates/north-store-sql/` untouched) |
| NorthExtensions | `eb22dafd6c92cb1299d09d54af3053405e893269` | PR #40 (`feat/block5-alignment-and-verification`) |

## Nine-front verification matrix

| # | Front | Verification performed | Observed result |
|---|---|---|---|
| 1 | Architecture | `Norte`: `scripts/check_layer_ownership.py`, `scripts/check-dependencies.sh`. `ICR`: `scripts/check-dependencies.sh`. `RAEP`: `scripts/check_dependencies.py --self-test`, `scripts/check_sources.py`. `North`: `scripts/check_architecture_docs.py`, `scripts/test_check_cargo_graph.py`, `scripts/check_cargo_graph.py` (`default`, `--no-default-features`, `--all-features`), `<= 300` physical lines per `.rs` file under `crates/` and `tests/`, empty diff on `crates/north-store-sql/`. `NorthExtensions`: `sh scripts/verify.sh` (including `scripts/architecture.py`), zero stale pins (`6196749e`, `e465f121`). | All passed. Single canonical Norte, ICR, and RAEP revision graph across all five repos. |
| 2 | Security | `cargo test --locked -p north-daemon --test security_redaction` (Debug redaction of bearer tokens and storage handles, invalid-config stderr redaction, `401` on missing/wrong WS bearer, `404` on query-string token and non-allowlisted paths, `403` on foreign `Origin` cookie routes); `tests/first_inference.py` negative bearer/binding checks; `c10_dogfood/run.py` unauthorized CLI reject & mismatched-agent session reject. | `security_redaction`: 3/3 PASS; CLI/daemon negative auth and agent-binding checks PASS. |
| 3 | Performance | RAEP Criterion suite on `7cd44fcd` (`benches/Cargo.toml`) and North release benchmarks (`cargo test --release --locked -p north-daemon --test bench_block5 -- --ignored --nocapture`). Full tables in [benchmarks.md](benchmarks.md). | `memory_admit_settle`: p50 `20 µs` (`52,459 ops/s`); `persistent_memory_admit_settle`: p50 `182 µs` (`5,300 ops/s`); `daemon_ws_submit_stream_terminal`: p50 `44,032 µs` (matching RAEP's `43.30 ms` loopback WS baseline). |
| 4 | Memory & longitudinal soak | Fast CI soak (`cargo test --locked -p north-store-memory --test soak_bounded soak_longitudinal_reclamation_stays_bounded`, 160 cycles per backend) and prolonged release soak (`NORTH_SOAK_CYCLES=1500 cargo test --release --locked -p north-store-memory --test soak_bounded soak_prolonged_rss_stability -- --ignored --nocapture`, 3,000 executions and 1,500 sessions per backend). | `Memory`: `+768 KiB` RSS delta (`0.064 s`). `PersistentMemory`: `+708 KiB` RSS delta (`95.169 s`), `9,402 bytes` disk footprint after compaction. |
| 5 | Telemetry (Option A) | Reuses existing `Norte` `norte-otel` without adding any telemetry crate, trait, layer, or bus to North, RAEP, or NorthExtensions. Verified `cargo test -p norte-otel --locked` (in `Norte`), `python3 tests/first_inference.py --experimental-http-metrics`, `python3 tests/first_inference.py --usage-recovery`, and `security_redaction` Debug checks. | `norte-otel`: 77/77 PASS. `--experimental-http-metrics`: PASS (no trace propagation). `--usage-recovery`: PASS (native usage survives `SIGKILL` with no resubmit). |
| 6 | Configuration | `cargo test --locked -p north-daemon --test config_profiles` covering reproducible `north.toml` profiles (`memory`, `persistent-memory` default and explicit `journal_path` with `[generation]`) reaching readiness and shutting down cleanly, plus fail-closed rejection of invalid configs. Documented in `NorthExtensions/docs/production.md`. | `config_profiles`: 2/2 PASS. |
| 7 | Interoperability (Rust ↔ WASM, B4.2) | `node --test packages/raep-client/tests/client.test.ts` (in `RAEP`), `node --test packages/north-domain/tests/adapter.test.ts` (in `North`), and `python3 tests/wasm_interop.py` building `north-domain-wasm` for `wasm32-unknown-unknown` (`--release`), generating `wasm-bindgen --target web` glue, and running headless Google Chrome against `examples/wasm_interop_server.rs` over cookie-authenticated WebSocket (`401` bad bearer, `201` `HttpOnly; SameSite=Strict` cookie, `discover`, `attach` service session, `submit`, streamed deltas, terminal `settled`, explicit FIFO `confirm_processed`). | `@raep/client`: 5/5 PASS. `@north/domain`: 7/7 PASS. Headless Chrome witness: PASS 6/6 consecutive runs (`domain=north.domain@2`, `text=hello-from-wasm`, `ackCount=8`, `tx_client=1052`, `tx_upstream=5271`). Residual observation: 2 earlier runs under concurrent heavy CPU load hit `WebError::Interrupted` at `step="events"` before the first delivered event (proxy vs server close root cause not yet isolated). |
| 8 | Product E2E | All 9 modes of `North/tests/first_inference.py` (`--memory-no-sql` on default build; `--memory`, `--binding-selection`, default SQLite+ICR, `--live-reconnect`, `--ready-shutdown`, `--usage-recovery`, `--fault-then-ok`, `--experimental-http-metrics` on `stock-sqlite` build) plus composed 5-extension `NorthExtensions/scripts/c10_dogfood/run.py` against `North cd5969b3` and `NorthExtensions eb22dafd` (`north-conversations-jsonl`, `north-filesystem`, `north-shell`, `north-compaction`, `north-agent-loop`). | 9/9 `first_inference.py` modes PASS. `c10_dogfood/run.py`: `ALL C.10 CLI + COMPOSED DAEMON DOGFOOD CHECKS PASSED` (auth reject, discover, agent session/conversation, `write`/`read`/`edit`/`search` fix, `shell` running `rustc --test`, compaction `0 -> 1`, submit/observe/cancel, mismatched-agent reject, reconnect `shell.query` + `conversations.read`, clean `SIGTERM` exit `0`). |
| 9 | Documentation | Added [benchmarks.md](benchmarks.md), this verification matrix, the Block 5 addendum in [acceptance.md](acceptance.md) (preserving `| W01 |`–`| W23 |` for `check_architecture_docs.py`), and updated `NorthExtensions/docs/production.md`. Verified `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --all-features --locked --no-deps`. | Docs written; `check_architecture_docs.py` valid; rustdoc clean with `-D warnings`. |

## Explicit exclusions

- **Front 10 — Publication:** excluded. No version bumps, git tags, GitHub
  releases, `cargo publish`, or `npm publish` were performed.
- **SQLite (`crates/north-store-sql/`):** untouched and out of scope for Block 5
  modifications.
- **Live billed provider calls:** none executed; all inference witnesses use
  deterministic local fixtures.
- **Protected historical artifacts:** `/home/jean/workspace/Raep-browser-e2e`
  and `/home/jean/workspace/north-mandate-20261217.II5L6f` were left untouched.
