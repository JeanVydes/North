//! Native RAEP 3.0 transport adapter reusing `raep-net`.
//!
//! Compiled only on non-WASM targets with the `native` feature enabled so
//! `wasm32-unknown-unknown` builds never pull `tokio`, `reqwest`, or sockets.

use crate::port::{ClientTransport, TransportFuture};
use north_domain::NorthDomain;
pub use raep_net::{Endpoint, Limits as NativeLimits, NetworkCarrier, NetworkError};
use std::fmt;

/// Wire binding selected by [`NativeTransport`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NativeMode {
    /// Bidirectional WebSocket speaking the `raep.v3` subprotocol.
    #[default]
    WebSocket,
    /// HTTP command POST paired with a Server-Sent Events stream.
    HttpSse,
}

/// Native [`ClientTransport`] pinning an immutable [`Endpoint`] and bearer
/// credential without exposing secrets in `Debug`.
#[derive(Clone)]
pub struct NativeTransport {
    endpoint: Endpoint,
    mode: NativeMode,
}

impl fmt::Debug for NativeTransport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NativeTransport")
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

impl NativeTransport {
    /// Creates a native WebSocket transport for `origin` using `bearer`.
    ///
    /// # Errors
    /// Returns [`NetworkError::Configuration`] on invalid origin or token.
    pub fn websocket(origin: &str, bearer: &str) -> Result<Self, NetworkError> {
        Ok(Self::from_endpoint(
            Endpoint::new(origin, bearer)?,
            NativeMode::WebSocket,
        ))
    }

    /// Creates a native HTTP command + SSE transport for `origin` using `bearer`.
    ///
    /// # Errors
    /// Returns [`NetworkError::Configuration`] on invalid origin or token.
    pub fn http_sse(origin: &str, bearer: &str) -> Result<Self, NetworkError> {
        Ok(Self::from_endpoint(
            Endpoint::new(origin, bearer)?,
            NativeMode::HttpSse,
        ))
    }

    /// Wraps an already-validated [`Endpoint`] with the selected [`NativeMode`].
    #[must_use]
    pub const fn from_endpoint(endpoint: Endpoint, mode: NativeMode) -> Self {
        Self { endpoint, mode }
    }

    /// Overrides transport limits before opening connections.
    ///
    /// # Errors
    /// Returns [`NetworkError::Configuration`] if any limit is out of bounds.
    pub fn with_limits(mut self, limits: NativeLimits) -> Result<Self, NetworkError> {
        self.endpoint = self.endpoint.with_limits(limits)?;
        Ok(self)
    }

    /// Returns the configured [`NativeMode`].
    #[must_use]
    pub const fn mode(&self) -> NativeMode {
        self.mode
    }
}

impl ClientTransport for NativeTransport {
    type Carrier = NetworkCarrier<NorthDomain>;

    fn open(&self) -> TransportFuture<'_, Self::Carrier> {
        let endpoint = self.endpoint.clone();
        let mode = self.mode;
        Box::pin(async move {
            match mode {
                NativeMode::WebSocket => endpoint.websocket::<NorthDomain>().await,
                NativeMode::HttpSse => endpoint.http_sse::<NorthDomain>().await,
            }
        })
    }
}
