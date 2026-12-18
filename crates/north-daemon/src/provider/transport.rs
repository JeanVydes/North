//! Last check before the one authorized transport handoff. Never parse or rebuild a request.

use super::{
    ProviderError,
    evidence::{Selection, current},
};
use norte::http::{HttpMethod, HttpRequest, HttpTransport, port::TransportFuture};
use std::sync::{Arc, Mutex};
use url::Url;

pub(super) struct Egress {
    selection: Selection,
    url: Url,
    transport: Arc<dyn HttpTransport>,
    /// Latest time observed for this binding, seeded with the instant of
    /// materialization; a clock that moves backwards fails closed.
    observed: Mutex<jiff::Timestamp>,
}

impl Egress {
    pub(super) fn new(
        selection: Selection,
        materialized_at: jiff::Timestamp,
        url: Url,
        transport: Arc<dyn HttpTransport>,
    ) -> Self {
        Self {
            selection,
            url,
            transport,
            observed: Mutex::new(materialized_at),
        }
    }

    /// Scope, evidence and clock are properties of THIS new effect: not of an
    /// earlier admission, a receipt lookup, or a stream observation.
    fn eligible(&self) -> bool {
        self.eligible_with(current)
    }

    /// The clock is read inside the synchronized section, so concurrent
    /// callers are ordered by the lock rather than by when each sampled the
    /// clock. The comparison, the floor update and the validity check happen
    /// under the same guard, which is released before any send awaits.
    ///
    /// `read` is the clock source: the system clock in production, a
    /// deterministic value in tests. It runs at most once, under the lock.
    fn eligible_with(&self, read: impl FnOnce() -> Result<jiff::Timestamp, ProviderError>) -> bool {
        let Ok(mut observed) = self.observed.lock() else {
            return false;
        };
        let Ok(now) = read() else {
            return false;
        };
        if now < *observed {
            return false;
        }
        *observed = now;
        self.selection.still_valid(now)
    }
}

impl HttpTransport for Egress {
    fn send(&self, request: HttpRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            let addressed = request.method == HttpMethod::Post && request.url() == &self.url;
            if !addressed || !self.eligible() {
                return Err(norte::Error::InvalidInput(
                    "runtime deployment is not eligible for this request".into(),
                ));
            }
            self.transport.send(request).await
        })
    }
}

#[cfg(test)]
#[path = "../../tests/private/provider/transport.rs"]
mod tests;
