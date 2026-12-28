//! Browser / `wasm32-unknown-unknown` RAEP 3.0 transport reusing `raep-web`.
//!
//! All `web_sys` objects stay pinned to `raep-web`'s `spawn_local` owner task,
//! so [`BrowserTransport`] and [`BrowserCarrier`] remain `Send` and never pull
//! `tokio` or native socket crates into WASM builds.

use crate::port::{ClientTransport, TransportFuture};
use north_domain::NorthDomain;
pub use raep_web::{BrowserCarrier, Limits as BrowserLimits, WebError};
use std::fmt;

/// Browser WebSocket [`ClientTransport`] speaking the `raep.v3` subprotocol.
///
/// Redacts both `url` and `headers` from `Debug` output so credentials never
/// reach logs.
#[derive(Clone)]
pub struct BrowserTransport {
    url: String,
    limits: BrowserLimits,
    headers: Vec<(String, String)>,
}

impl fmt::Debug for BrowserTransport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BrowserTransport")
            .field("limits", &self.limits)
            .field("header_count", &self.headers.len())
            .finish_non_exhaustive()
    }
}

fn valid_ws_url(url: &str) -> bool {
    !url.is_empty()
        && (url.starts_with("wss://") || url.starts_with("ws://"))
        && !url.chars().any(|ch| ch.is_whitespace() || ch.is_control())
}

fn valid_limits(limits: BrowserLimits) -> bool {
    limits.max_frame_bytes > 0
        && limits.inbound_capacity > 0
        && limits.outbound_capacity > 0
        && limits.max_buffered_bytes > 0
        && !limits.connect_timeout.is_zero()
}

fn valid_header(name: &str, value: &str) -> bool {
    let allowed = name.eq_ignore_ascii_case("cookie")
        || name.eq_ignore_ascii_case("origin")
        || name.eq_ignore_ascii_case("authorization");
    allowed && !value.is_empty() && !value.chars().any(|ch| matches!(ch, '\r' | '\n' | '\0'))
}

impl BrowserTransport {
    /// Creates a browser WebSocket transport using runtime-managed cookies.
    ///
    /// # Errors
    /// Returns [`WebError::Configuration`] for an invalid WebSocket URL.
    pub fn websocket(url: impl Into<String>) -> Result<Self, WebError> {
        let url = url.into();
        if !valid_ws_url(&url) {
            return Err(WebError::Configuration);
        }
        Ok(Self {
            url,
            limits: BrowserLimits::default(),
            headers: Vec::new(),
        })
    }

    /// Overrides explicit frame, queue, buffer, and connect-deadline bounds.
    ///
    /// # Errors
    /// Returns [`WebError::Configuration`] if any bound is zero.
    pub fn with_limits(mut self, limits: BrowserLimits) -> Result<Self, WebError> {
        if !valid_limits(limits) {
            return Err(WebError::Configuration);
        }
        self.limits = limits;
        Ok(self)
    }

    /// Configures allowlisted upgrade headers (`cookie`, `origin`, `authorization`)
    /// for header-capable WASM runtimes (such as Node.js >= 22 Undici WebSocket).
    ///
    /// Browsers should omit upgrade headers and rely on `HttpOnly; SameSite=Strict`
    /// cookies.
    ///
    /// # Errors
    /// Returns [`WebError::Configuration`] for disallowed header names or invalid values.
    pub fn with_headers(mut self, headers: Vec<(String, String)>) -> Result<Self, WebError> {
        if !headers
            .iter()
            .all(|(name, value)| valid_header(name, value))
        {
            return Err(WebError::Configuration);
        }
        self.headers = headers;
        Ok(self)
    }
}

impl ClientTransport for BrowserTransport {
    type Carrier = BrowserCarrier<NorthDomain>;

    fn open(&self) -> TransportFuture<'_, Self::Carrier> {
        let url = self.url.clone();
        let limits = self.limits;
        let headers = self.headers.clone();
        Box::pin(async move {
            if headers.is_empty() {
                BrowserCarrier::connect(url, limits).await
            } else {
                BrowserCarrier::connect_with_headers(url, limits, headers).await
            }
        })
    }
}
