# `@north/domain`

Specialized browser adapter implementing `@raep/client`'s `DomainAdapter` for
`north.domain@2` using `crates/north-domain-wasm`.

- Monomorphizes `raep_client::Client<NorthDomain, BrowserCarrier<NorthDomain>>`
  in Rust via `wasm-bindgen`; preserves full Rust-side validation of
  `NorthDomain` invariants (`UnsupportedPresentation`, `NorthResourceKind`,
  typed IDs).
- Zero `tokio`, zero `unsafe`.
- Uses browser-managed `HttpOnly; SameSite=Strict` session cookies minted by
  `@raep/client` (`POST /raep/v3/session`); bearer tokens are never placed in
  WebSocket URLs or subprotocols.
- Build the WASM package with:
  ```bash
  cargo build -p north-domain-wasm --release --target wasm32-unknown-unknown
  wasm-bindgen --target web --out-dir packages/north-domain/pkg \
    target/wasm32-unknown-unknown/release/north_domain_wasm.wasm
  ```
