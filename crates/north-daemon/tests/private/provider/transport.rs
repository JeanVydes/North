//! Private temporal-egress unit tests; the production clock is not injectable.

use super::*;
use crate::provider::evidence::{Declared, Origin, Selection};
use icr::knowledge::Applicability;
use std::sync::Arc;

struct Noop;
impl HttpTransport for Noop {
    fn send(&self, _: HttpRequest) -> TransportFuture<'_> {
        Box::pin(async { Err(norte::Error::InvalidInput("noop".into())) })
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
    let declared: Declared = serde_json::from_str(
        r#"{"provider":"local","wire":"openai.chat","model":"m",
        "capabilities":{"modalities":{"input":{"text":{}},"output":["text"]}}}"#,
    )
    .expect("declared");
    Selection {
        origin: Origin::Declared(Box::new(declared)),
        scope: Applicability::unrestricted(),
        stable,
        evidence_stable: None,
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
