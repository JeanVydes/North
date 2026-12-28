//! Optional native WebSocket transport adapter reusing `raep-net`.
//!
//! Enabled solely via the `net` feature so the default `north-client` build
//! remains free of `tokio`, `reqwest`, and native sockets (and compiles cleanly
//! for `wasm32-unknown-unknown`).

use north_domain::NorthDomain;
use raep_net::{Endpoint, Limits, NetworkCarrier, NetworkError};

/// Connects an official RAEP 3.0 native WebSocket carrier for `NorthDomain`.
///
/// The bearer credential is pinned inside `Endpoint` and never enters
/// [`crate::ClientConfig`] or `Debug` output.
///
/// # Errors
/// Returns [`NetworkError`] on invalid origin/token, TLS failure, timeout, or
/// subprotocol mismatch.
pub async fn connect_websocket(
    origin: &str,
    bearer: &str,
    limits: Option<Limits>,
) -> Result<NetworkCarrier<NorthDomain>, NetworkError> {
    let mut endpoint = Endpoint::new(origin, bearer)?;
    if let Some(limits) = limits {
        endpoint = endpoint.with_limits(limits)?;
    }
    endpoint.websocket::<NorthDomain>().await
}
