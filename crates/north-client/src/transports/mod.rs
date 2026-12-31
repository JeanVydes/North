//! Built-in target-gated transports, side by side: one file per runtime.
//!
//! Mirrors Norte's `norte-http::transports` layout:
//! - `native`: non-WASM targets, over `raep-net` (WebSocket or HTTP + SSE).
//! - `browser`: `wasm32-unknown-unknown`, over `raep-web` (`BrowserCarrier`,
//!   keeping [`crate::ClientTransport`] and [`crate::NorthClient`] futures `Send`).
//!
//! WASI, edge workers, mobile hosts, and tests can disable default features and
//! implement [`crate::ClientTransport`] directly.

#[cfg(all(not(target_family = "wasm"), feature = "native"))]
pub mod native;

#[cfg(all(target_arch = "wasm32", target_os = "unknown", feature = "browser"))]
pub mod browser;
