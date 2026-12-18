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
mod tests {
    use super::*;
    use crate::provider::evidence::{Declared, Origin, Selection};
    use icr::knowledge::Applicability;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct Noop;
    impl HttpTransport for Noop {
        fn send(&self, _: HttpRequest) -> TransportFuture<'_> {
            Box::pin(async { Err(norte::Error::InvalidInput("noop".into())) })
        }
    }

    /// Counts transport handoffs so a rejection can be shown to have no effect.
    struct Witness(AtomicUsize);
    impl HttpTransport for Witness {
        fn send(&self, _: HttpRequest) -> TransportFuture<'_> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Err(norte::Error::InvalidInput("witness".into())) })
        }
    }

    fn at(seconds: i64) -> jiff::Timestamp {
        "2026-06-01T00:00:00Z"
            .parse::<jiff::Timestamp>()
            .expect("base timestamp")
            .checked_add(std::time::Duration::from_secs(
                u64::try_from(seconds).expect("nonnegative offset"),
            ))
            .expect("timestamp")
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

    fn egress(stable: Option<jiff::Timestamp>, transport: Arc<dyn HttpTransport>) -> Egress {
        Egress::new(
            selection(stable),
            at(100),
            "https://127.0.0.1/v1/chat/completions"
                .parse()
                .expect("url"),
            transport,
        )
    }

    #[test]
    fn clock_rewind_before_first_send_is_rejected() {
        let egress = egress(None, Arc::new(Noop));
        assert!(!egress.eligible_with(|| Ok(at(99))));
        assert!(egress.eligible_with(|| Ok(at(100))));
    }

    #[test]
    fn a_later_rewind_is_rejected_and_keeps_the_floor() {
        let egress = egress(None, Arc::new(Noop));
        assert!(egress.eligible_with(|| Ok(at(110))));
        assert!(!egress.eligible_with(|| Ok(at(105))));
        assert!(!egress.eligible_with(|| Ok(at(109))));
        assert!(egress.eligible_with(|| Ok(at(110))));
    }

    #[test]
    fn the_exact_expiration_boundary_is_exclusive() {
        let egress = egress(Some(at(200)), Arc::new(Noop));
        assert!(egress.eligible_with(|| Ok(at(199))));
        assert!(!egress.eligible_with(|| Ok(at(200))));
    }

    #[test]
    fn a_rejection_has_no_transport_effect() {
        let witness = Arc::new(Witness(AtomicUsize::new(0)));
        let request = || {
            HttpRequest::to(
                "https://127.0.0.1/v1/chat/completions"
                    .parse()
                    .expect("url"),
                HttpMethod::Post,
            )
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let expired = egress(Some(at(0)), witness.clone());
        assert!(runtime.block_on(expired.send(request())).is_err());
        assert_eq!(witness.0.load(Ordering::SeqCst), 0);
        let admissible = egress(None, witness.clone());
        assert!(runtime.block_on(admissible.send(request())).is_err());
        assert_eq!(witness.0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn concurrent_reads_are_ordered_by_the_lock() {
        let egress: Arc<Egress> = Arc::new(egress(None, Arc::new(Noop)));
        let clock = Arc::new(Mutex::new(100_i64));
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let egress = Arc::clone(&egress);
                let clock = Arc::clone(&clock);
                std::thread::spawn(move || {
                    egress.eligible_with(|| {
                        let mut tick = clock.lock().expect("clock");
                        *tick += 1;
                        Ok(at(*tick))
                    })
                })
            })
            .collect();
        for worker in workers {
            assert!(worker.join().expect("worker"));
        }
    }
}
