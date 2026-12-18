//! Private quirk reconciliation tests; North does not expose evidence projection.

use super::*;
use norte::http::{Quirk, Quirks, StreamTermination};

fn asserted(quirk: Quirk) -> Quirks {
    let mut quirks = Quirks::new();
    quirks.insert(quirk);
    quirks
}

#[test]
fn contradictory_stream_termination_is_disputed() {
    let asserted = asserted(Quirk::StreamTermination(
        StreamTermination::SentinelRequired,
    ));
    assert!(matches!(
        cross_check(
            &asserted,
            Some(Quirk::StreamTermination(
                StreamTermination::FinishEventRequired
            ))
        ),
        Err(EvidenceError::Disputed)
    ));
    assert!(
        cross_check(
            &asserted,
            Some(Quirk::StreamTermination(
                StreamTermination::SentinelRequired
            ))
        )
        .is_ok()
    );
    assert!(cross_check(&asserted, None).is_ok());
}
