//! Last check before the one authorized transport handoff. Never parse or rebuild a request.

use super::evidence::{Selection, current};
use norte::http::{HttpMethod, HttpRequest, HttpTransport, port::TransportFuture};
use std::sync::{Arc, Mutex};
use url::Url;

pub(super) struct Egress {
    selection: Selection,
    url: Url,
    transport: Arc<dyn HttpTransport>,
    /// Latest time observed for this binding; a clock that moves backwards fails closed.
    observed: Mutex<Option<jiff::Timestamp>>,
}

impl Egress {
    pub(super) fn new(selection: Selection, url: Url, transport: Arc<dyn HttpTransport>) -> Self {
        Self {
            selection,
            url,
            transport,
            observed: Mutex::new(None),
        }
    }

    /// Scope, evidence and clock are properties of THIS new effect: not of an
    /// earlier admission, a receipt lookup, or a stream observation.
    ///
    /// The clock is read while the floor is held, so concurrent requests are
    /// ordered by the lock rather than by when each read the clock.
    fn eligible(&self) -> bool {
        let Ok(mut observed) = self.observed.lock() else {
            return false;
        };
        let Ok(now) = current() else {
            return false;
        };
        if observed.as_ref().is_some_and(|last| now < *last) {
            return false;
        }
        *observed = Some(now);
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
