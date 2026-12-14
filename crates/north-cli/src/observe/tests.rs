//! Presentation checks independent of the wire fixture.
use super::{Entry, Error, Projection};
use raep_types::{
    Event, ExecutionId, ExecutionLifecycle, ExecutionOutcome, MessageEvent, MessageId, Observed,
    Sequence, Withheld,
};

#[test]
fn withheld_is_a_position_without_an_execution() -> Result<(), Error> {
    let mut projection = Projection::default();
    projection.apply(Sequence::MIN, &Event::Withheld(Withheld {}), None)?;
    let entries = projection.finish()?;
    assert!(
        matches!(entries.as_slice(), [Entry::Withheld { sequence }] if *sequence == Sequence::MIN)
    );
    Ok(())
}

#[test]
fn neither_unsettled_nor_abandoned_text_is_complete() -> Result<(), Error> {
    let mut unsettled = Projection::default();
    let id = ExecutionId::generate();
    unsettled.lifecycle(Sequence::MIN, &id, &ExecutionLifecycle::Admitted)?;
    assert!(matches!(unsettled.finish(), Err(Error::Incomplete)));

    let mut abandoned = Projection::default();
    abandoned.lifecycle(Sequence::MIN, &id, &ExecutionLifecycle::Admitted)?;
    let open = Event::Message(Observed {
        execution: id.clone(),
        value: MessageEvent::Opened(MessageId::generate()),
    });
    abandoned.apply(Sequence::new(2).ok_or(Error::Limit)?, &open, None)?;
    let terminal = ExecutionLifecycle::Settled {
        outcome: ExecutionOutcome::Completed { stop_reason: None },
    };
    assert!(matches!(
        abandoned.lifecycle(Sequence::new(3).ok_or(Error::Limit)?, &id, &terminal),
        Err(Error::Incomplete)
    ));
    Ok(())
}

#[test]
fn unknown_external_effect_is_not_a_definite_failure() -> Result<(), Box<dyn std::error::Error>> {
    use raep_types::{ErrorCode, StandardErrorCode};

    for (code, expected) in [
        (StandardErrorCode::Indeterminate, "indeterminate"),
        (StandardErrorCode::BackendFailure, "failed"),
    ] {
        let mut projection = Projection::default();
        let id = ExecutionId::new("example")?;
        projection.lifecycle(Sequence::MIN, &id, &ExecutionLifecycle::Admitted)?;
        let phase = ExecutionLifecycle::Settled {
            outcome: ExecutionOutcome::Failed {
                code: ErrorCode::Standard(code),
                message: "private diagnostic".into(),
                retryable: true,
            },
        };
        projection.lifecycle(Sequence::new(2).ok_or(Error::Limit)?, &id, &phase)?;
        let mut output = Vec::new();
        crate::printable::write(&projection.finish()?, &mut output)?;
        let exact = format!(
            r#"[{{"kind":"settled","sequence":2,"execution":"example","outcome":"{expected}"}}]"#
        );
        assert_eq!(output, format!("{exact}\n").as_bytes());
    }
    Ok(())
}
