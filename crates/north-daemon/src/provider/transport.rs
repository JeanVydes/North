//! Last check before the one authorized transport handoff. Never parse or rebuild a request.

use super::evidence::{Selector, current};
use icr::{Registry, ResolvedContract};
use norte::http::{HttpMethod, HttpRequest, HttpTransport, port::TransportFuture};
use std::sync::Arc;
use url::Url;

pub(super) struct Egress {
    pub(super) registry: Arc<Registry>,
    pub(super) selection: Selector,
    pub(super) materialized: Box<ResolvedContract>,
    pub(super) url: Url,
    pub(super) transport: Arc<dyn HttpTransport>,
}

impl HttpTransport for Egress {
    fn send(&self, request: HttpRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            // Scope and time are properties of THIS new effect: not of an
            // earlier admission, a receipt lookup, or a stream observation.
            let eligible = request.method == HttpMethod::Post
                && request.url() == &self.url
                && current().is_ok_and(|now| {
                    self.selection
                        .resolve(&self.registry, now)
                        .is_ok_and(|current| current.contract == self.materialized)
                });
            if !eligible {
                return Err(norte::Error::InvalidInput(
                    "runtime deployment is not eligible for this request".into(),
                ));
            }
            self.transport.send(request).await
        })
    }
}
