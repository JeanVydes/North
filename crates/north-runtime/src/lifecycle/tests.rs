//! Transition invariants that must hold before any storage mutation.
use super::*;

#[test]
fn rejected_or_exhausted_transitions_do_not_create_events() {
    let (cancelled, event) = Snapshot::admitted().advance(Change::Cancel).unwrap();
    assert_eq!(event, Some(Observation::Terminal(Outcome::Cancelled)));
    assert!(matches!(
        cancelled.advance(Change::Start),
        Err(InvalidTransition::State)
    ));
    let exhausted = Snapshot::restore(
        Revision::new(u64::MAX),
        Cursor::new(u64::MAX),
        State::Active,
        Usage::default(),
    )
    .unwrap();
    assert_eq!(
        exhausted.advance(Change::Recover),
        Err(InvalidTransition::Exhausted)
    );
}

#[test]
fn recovery_cannot_erase_uncertainty_during_cancellation() {
    let (active, _) = Snapshot::admitted().advance(Change::Start).unwrap();
    let (cancelling, event) = active.advance(Change::Cancel).unwrap();
    assert!(event.is_none());
    let (settled, observation) = cancelling.advance(Change::Recover).unwrap();
    assert_eq!(settled.state(), State::Terminal(Outcome::Indeterminate));
    assert_eq!(
        observation,
        Some(Observation::Terminal(Outcome::Indeterminate))
    );
    assert!(settled.advance(Change::Start).is_err());
}

#[test]
fn contradictory_persisted_snapshots_fail_closed() {
    for (rev, cursor, state, usage) in [
        (1, 1, State::Terminal(Outcome::Completed), Usage::default()),
        (
            1,
            1,
            State::Terminal(Outcome::Cancelled),
            Usage::new(None, Some(1)),
        ),
        (3, 1, State::Cancelling, Usage::default()),
        (2, 3, State::Active, Usage::default()),
        (2, 2, State::Active, Usage::new(Some(10), None)),
    ] {
        assert_eq!(
            Snapshot::restore(Revision::new(rev), Cursor::new(cursor), state, usage),
            Err(InvalidInput::Snapshot)
        );
    }
}
