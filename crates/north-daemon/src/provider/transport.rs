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
            observed: Mutex::new(Some(materialized_at)),
        }
    }

    /// Scope, evidence and clock are properties of THIS new effect: not of an
    /// earlier admission, a receipt lookup, or a stream observation.
    ///
    /// The clock is read while the floor is held, so concurrent requests are
    /// ordered by the lock rather than by when each read the clock.
    fn eligible(&self) -> bool {
        let Ok(now) = current() else {
            return false;
        };
        self.eligible_at(now)
    }

    fn eligible_at(&self, now: jiff::Timestamp) -> bool {
        let Ok(mut observed) = self.observed.lock() else {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::evidence::{Declared, Origin, Selection};
    use icr::knowledge::Applicability;

    struct Noop;
    impl HttpTransport for Noop {
        fn send(&self, _: HttpRequest) -> TransportFuture<'_> {
            Box::pin(async { Err(norte::Error::InvalidInput("noop".into())) })
        }
    }

    fn selection(stable: Option<jiff::Timestamp>) -> Selection {
        let declared: Declared = serde_json::from_value(serde_json::json!({
            "provider":"local","wire":"openai.chat","model":"m",
            "capabilities":{"modalities":{"input":{"text":{}},"output":["text"]}}
        }))
        .expect("declared");
        Selection {
            origin: Origin::Declared(Box::new(declared)),
            scope: Applicability::unrestricted(),
            stable,
        }
    }

    #[test]
    fn clock_rewind_before_first_send_is_rejected() {
        let materialized: jiff::Timestamp = "2026-06-01T00:00:00Z".parse().expect("ts");
        let before: jiff::Timestamp = "2026-05-31T23:59:59Z".parse().expect("ts");
        let egress = Egress::new(
            selection(None),
            materialized,
            "https://127.0.0.1/v1/chat/completions"
                .parse()
                .expect("url"),
            Arc::new(Noop),
        );
        assert!(!egress.eligible_at(before));
    }
}
