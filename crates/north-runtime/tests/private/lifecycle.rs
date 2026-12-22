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
            usage(None, Some(1)),
        ),
        (3, 1, State::Cancelling, Usage::default()),
        (2, 3, State::Active, Usage::default()),
        (1, 1, State::Active, usage(Some(10), None)),
        (
            2,
            2,
            State::Terminal(Outcome::Failed),
            usage(Some(10), None),
        ),
    ] {
        assert_eq!(
            Snapshot::restore(Revision::new(rev), Cursor::new(cursor), state, usage),
            Err(InvalidInput::Snapshot)
        );
    }
}

fn usage(input: Option<u64>, output: Option<u64>) -> Usage {
    let mut usage = Usage::default();
    usage.input_tokens = input;
    usage.output_tokens = output;
    usage
}

#[test]
fn complete_usage_reports_replace_without_summing_and_survive_recovery()
-> Result<(), InvalidTransition> {
    let (mut state, _) = Snapshot::admitted().advance(Change::Start)?;
    let full = usage(Some(10), Some(8));
    let latest = usage(None, Some(9));
    for report in [full.clone(), full, latest.clone()] {
        let event = Box::new(StreamEvent::Usage(report.clone()));
        let (next, observed) = state.advance(Change::Observe(event.clone()))?;
        assert_eq!(observed, Some(Observation::Inference(event)));
        assert_eq!(next.usage(), &report);
        state = next;
    }
    let (recover, _) = state.advance(Change::Recover)?;
    assert_eq!(recover.state(), State::Terminal(Outcome::Indeterminate));
    assert_eq!(recover.usage(), &latest);
    let (settled, _) = state.advance(Change::Settle(Outcome::Completed))?;
    assert_eq!(settled.usage(), &latest);
    assert_eq!(settled.state(), State::Terminal(Outcome::Completed));
    Ok(())
}
