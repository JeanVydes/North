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
| RAEP | `431789e63a08ce81c03c59f4d57a1fb0addc1c8f` | Merged PR #23 (`main`, 9/9 PR CI green) |
| North | Base `cd5969b3a599f9a499dcdb6da9df59942a39bf35` | PR #105 (`feat/block5-integral-verification`, `crates/north-store-sql/` untouched) |
| NorthExtensions | PR #40 (`feat/block5-alignment-and-verification`) | Aligned to RAEP #23 and North #105 |

## Block 3 & Block 4.1 targeted remediations

| ID | Summary | Verification |
|---|---|---|
| B3-01 | Controller handoff fencing before `Submit`, `Steer`, `StreamInput`, and `Transfer` in RAEP #23 (`431789e6`); `Close` stays fenced by `begin_close()`. `ReadOnly` operations retain their own policy and do not require controller authority. | `RAEP` `submit_execute_admitted_denies_after_controller_loss` & `durable_process_restart` 8/8; `North` `crates/north-daemon/tests/fencing_matrix.rs` (displaced controller rejected on `Submit` and mutating `Invoke`; revoked grant rejected with `Forbidden` before dispatch). |
| B3-02 | Recovery without checkpoint, after gap, after unconfirmed mid-delivery drop, lost-response retry, and across daemon restart with bounded journal retention. Note: `raep_server` uses a fresh random owner UUID per instance and does not release journal leases on shutdown, so a restarted daemon waits for the `5s` `ownership_lease` before reacquiring the session. | `crates/north-daemon/tests/recovery_matrix.rs` (3/3 PASS covering same-client reconnect, fresh-client reattach, unconfirmed mid-delivery redelivery, idempotent retry, unreclaimed `after: None`, ACK-reclaimed gap reporting, expired cursor after restart, missing checkpoint after restart, and retained tail replay with zero re-admission). |
| B3-03 | Retained behavior operations fail closed before effect when paired with `PersistentJournal`. | `crates/north-daemon/tests/retained_durable_boundary.rs` (`StandardErrorCode::Unsupported`, `calls == 0`). Durable retained results remain unsupported by contract. |
| B3-04 (H15) | Retryable vs non-retryable `RuntimeError::Failed` taxonomy in RAEP #23; safe structured stderr diagnostics in `north-daemon/src/wire/host.rs` (`closed`, `capacity_limit`, `corrupt`, `store`, `indeterminate`; `E::Limit` marked `retryable: true`). | `RAEP` `effects/tests.rs`; `North` `crates/north-daemon/tests/error_taxonomy.rs`. |
| B3-05 | Minimal public-contract operation consumer witness. | `crates/north-daemon/tests/external_consumer.rs` (duplicate rejection and explicit grants). |
| B4-01 | Validate pre-existing default `<path>/raep-journal` with `check_private_dir` (rejecting symlinks and non-`0700` dirs) and reject `journal_path == path` in `config/storage.rs` and `service/durable.rs`. | `crates/north-daemon/tests/journal_security.rs` (2/2 PASS: permissions, symlink, lock contention, corrupt journal fail-closed without overwriting files). |
| B4-02 | Check `seq.checked_add(1)` in `north-store-memory/src/persist/wal.rs` before setting `self.poisoned = true` or performing durable writes. | `sequence_exhaustion_fails_before_any_durable_write` PASS. |

## Nine-front verification matrix

| # | Front | Verification performed | Observed result |
|---|---|---|---|
| 1 | Architecture | `Norte`: `scripts/check_layer_ownership.py`, `scripts/check-dependencies.sh`. `ICR`: `scripts/check-dependencies.sh`. `RAEP`: `scripts/check_dependencies.py --self-test`, `scripts/check_sources.py`. `North`: `scripts/check_architecture_docs.py`, `scripts/test_check_cargo_graph.py`, `scripts/check_cargo_graph.py` (`default`, `--no-default-features`, `--all-features`), `<= 300` physical lines per `.rs` file under `crates/` and `tests/`, empty diff on `crates/north-store-sql/`. `NorthExtensions`: `scripts/architecture.py` and hosted CI. | All passed. Single canonical Norte, ICR, and RAEP revision graph across all five repos. |
| 2 | Security | `cargo test --locked -p north-daemon --test security_redaction` (Debug redaction of bearer tokens and storage handles, invalid-config stderr redaction, `401` on missing/wrong WS bearer, `404` on query-string token and non-allowlisted paths, `403` on foreign `Origin` cookie routes); `journal_security.rs` (2/2); `fencing_matrix.rs` (1/1); `tests/first_inference.py` negative bearer/binding checks; `c10_dogfood/run.py` unauthorized CLI reject & mismatched-agent session reject. | `security_redaction`: 3/3 PASS; `journal_security`: 2/2 PASS; `fencing_matrix`: 1/1 PASS; CLI/daemon negative auth and agent-binding checks PASS. |
| 3 | Performance | RAEP Criterion suite on `7cd44fcd` (`benches/Cargo.toml`) and North release benchmarks (`cargo test --release --locked -p north-daemon --test bench_block5 -- --ignored --nocapture`). Full tables in [benchmarks.md](benchmarks.md). | `memory_admit_settle`: p50 `20 µs` (`52,459 ops/s`); `persistent_memory_admit_settle`: p50 `182 µs` (`5,300 ops/s`); `daemon_ws_submit_stream_terminal`: p50 `44,032 µs` (matching RAEP's `43.30 ms` loopback WS baseline). |
| 4 | Memory & longitudinal soak | Fast CI soak (`soak_longitudinal_reclamation_stays_bounded`, 160 cycles per backend), prolonged release soak (`NORTH_SOAK_CYCLES=1500 cargo test --release --locked -p north-store-memory --test soak_bounded soak_prolonged_rss_stability -- --ignored --nocapture`), and scheduled weekly workflow `.github/workflows/soak.yml`. | `Memory`: `+768 KiB` RSS delta (`0.064 s`). `PersistentMemory`: `+708 KiB` RSS delta (`95.169 s`), `9,402 bytes` disk footprint after compaction. |
| 5 | Telemetry (Option A) | Reuses existing `Norte` `norte-otel` without adding any telemetry crate, trait, layer, or bus to North, RAEP, or NorthExtensions. Verified `norte-otel` (77/77 in `Norte`), `crates/north-daemon/tests/telemetry_correlation.rs` (1/1 PASS), `python3 tests/first_inference.py --experimental-http-metrics`, `--usage-recovery`, and `security_redaction` Debug checks. | `norte-otel`: 77/77 PASS; `telemetry_correlation`: 1/1 PASS (strips high-cardinality/secret attributes); `--experimental-http-metrics` and `--usage-recovery`: PASS. |
| 6 | Configuration | `cargo test --locked -p north-daemon --test config_profiles` covering reproducible `north.toml` profiles (`memory`, `persistent-memory` default and explicit `journal_path` with `[generation]`) reaching readiness and shutting down cleanly via real `SIGTERM` (exit `0`), plus fail-closed rejection of invalid configs. Documented in `NorthExtensions/docs/production.md`. | `config_profiles`: 2/2 PASS. |
| 7 | Interoperability (Rust ↔ WASM, B4.2) | `RAEP #23` (`431789e6`): Node timers in `raep-web/src/timer.rs`, `BrowserCarrier::connect_with_headers` (strict allowlist, `Carrier<D>: Send`, zero `unsafe`, zero `tokio`), `@raep/client` Node `Set-Cookie`/bearer + Node 22/24 CI matrix (6/6 tests, `tsc --noEmit`). `North #105`: `cargo run -p north-domain --example generate_ts_types -- --check`, `packages/north-domain` (`tsc --noEmit` PASS, 10/10 Node unit tests PASS), `scripts/check_wasm_artifacts.py` (`raw_bytes=3273843`, `gzip9_bytes=761243`, `sha256=0c09cce299de3dee500eae03fa11b9cf4e816919c68d8e7de386bbca02cfc6ab`, budgets `raw<=3600000`, `gzip9<=850000`), `tests/wasm_node_interop.py` (cookie + bearer), and headless Chrome `tests/wasm_interop.py` driving the full public SDK path (`RaepClient.connect` → `createNorthDomainAdapter` → `north-domain-wasm` → `northd`). Wired into `.github/workflows/verify.yml`. | All local Node, TS, artifact-budget, and Chrome checks PASS. Hosted `wasm` job PASS in PR #105. |
| 8 | Product E2E | All 9 modes of `North/tests/first_inference.py` (`--memory-no-sql` on default build; `--memory`, `--binding-selection`, default SQLite+ICR, `--live-reconnect`, `--ready-shutdown`, `--usage-recovery`, `--fault-then-ok`, `--experimental-http-metrics` on `stock-sqlite` build) plus composed 5-extension `NorthExtensions/scripts/c10_dogfood/run.py` against `North cd5969b3` and `NorthExtensions eb22dafd` (deterministic local provider fixture, not a live billed API). | 9/9 `first_inference.py` modes PASS. `c10_dogfood/run.py`: `ALL C.10 CLI + COMPOSED DAEMON DOGFOOD CHECKS PASSED`. |
| 9 | Documentation | Updated [benchmarks.md](benchmarks.md), [retained-results.md](retained-results.md), this verification matrix, the Block 5 addendum in [acceptance.md](acceptance.md) (preserving `| W01 |`–`| W23 |`), `storage-correction.md`, `historical-gaps.md`, and `NorthExtensions/docs/production.md`. | `check_architecture_docs.py` valid (167 traceable sections). |

## Explicit exclusions & unsupported boundaries

- **Front 10 — Publication:** excluded. No version bumps, git tags, GitHub
  releases, `cargo publish`, or `npm publish` were performed.
- **Durable retained results (B3-03):** unsupported by contract; retained
  operations fail closed on `PersistentJournal` before effects.
- **SQLite (`crates/north-store-sql/`):** untouched and out of scope for Block 5
  modifications.
- **Live billed provider calls:** none executed; all inference witnesses use
  deterministic local fixtures.
- **Protected historical artifacts:** `/home/jean/workspace/Raep-browser-e2e`
  (`6bdebcebd54c05ea439d1450fd1e639c2e24c1b0`) and
  `/home/jean/workspace/north-mandate-20261217.II5L6f` were left untouched.
