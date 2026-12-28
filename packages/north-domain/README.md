# `@north/domain`

Specialized browser and Node.js (>= 22) adapter implementing `@raep/client`'s
`DomainAdapter` for `north.domain@2` using `crates/north-domain-wasm`.

- Monomorphizes `raep_client::Client<NorthDomain, BrowserCarrier<NorthDomain>>`
  in Rust via `wasm-bindgen`; preserves full Rust-side validation of
  `NorthDomain` invariants (`UnsupportedPresentation`, `NorthResourceKind`,
  typed IDs).
- Zero `tokio`, zero `unsafe`. Remains `private: true` (unpublished).
- **Browser authentication:** uses `HttpOnly; SameSite=Strict` session cookies
  minted by `@raep/client` (`POST /raep/v3/session`); bearer tokens never
  appear in WebSocket URLs or subprotocols.
- **Node.js >= 22 authentication:** supports both `"cookie"` (extracting
  `Set-Cookie` and forwarding via `connect_with_headers`) and `"bearer"`
  (sending `Authorization: Bearer <token>` on the WebSocket upgrade header,
  rejected in browsers).

## Generated TypeScript contracts

`src/generated.ts` is generated from `crates/north-domain`:

```bash
cargo run -p north-domain --example generate_ts_types
cargo run -p north-domain --example generate_ts_types -- --check
```

Do not edit `src/generated.ts` by hand.

## Build, type-check, and tests

```bash
cargo +1.94.0 build --locked -p north-domain-wasm --release --target wasm32-unknown-unknown
wasm-bindgen --target web --out-dir packages/north-domain/pkg \
  target/wasm32-unknown-unknown/release/north_domain_wasm.wasm
python3 scripts/check_wasm_artifacts.py
npx --yes -p typescript@5.9 tsc -p packages/north-domain/tsconfig.json --noEmit
node --test packages/north-domain/tests/adapter.test.ts
python3 tests/wasm_node_interop.py
python3 tests/wasm_interop.py
```
