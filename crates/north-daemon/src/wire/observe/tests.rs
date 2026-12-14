//! Regression oracles for the narrow text projection.

use super::*;

fn text(text: &str) -> Observation {
    Observation::Inference(Box::new(StreamEvent::TextDelta {
        index: 0,
        text: text.into(),
    }))
}

fn ready() -> Position {
    Position {
        cursor: Cursor::new(1),
        progress: Progress::BeforeText,
    }
}

#[test]
fn observation_replay_preserves_message_identity_and_utf8_offsets()
-> Result<(), Box<dyn std::error::Error>> {
    let id = ExecutionId::generate();
    let first = text("é");
    let (opened, event) = ready()
        .project(&id, Cursor::new(2), first.clone())?
        .ok_or("missing opening")?;
    assert!(matches!(
        event,
        Event::Message(Observed {
            value: MessageEvent::Opened(_),
            ..
        })
    ));
    let (added, part) = Position::decode(&opened)?
        .project(&id, Cursor::new(2), first.clone())?
        .ok_or("missing part")?;
    assert_eq!(
        Position::decode(&opened)?.project(&id, Cursor::new(2), first)?,
        Some((added.clone(), part))
    );
    let (_, event) = Position::decode(&added)?
        .project(&id, Cursor::new(3), text("!"))?
        .ok_or("missing delta")?;
    assert!(matches!(
        event,
        Event::Message(Observed {
            value: MessageEvent::PartDelta(PartDelta { offset: 2, .. }),
            ..
        })
    ));
    Ok(())
}

#[test]
fn uncertain_settlement_is_not_a_retryable_failure() -> Result<(), RuntimeError> {
    let id = ExecutionId::generate();
    let last_text = Position {
        cursor: Cursor::new(2),
        progress: Progress::Appending(NonZeroU64::MIN),
    };
    let terminal = Observation::Terminal(Outcome::Indeterminate);
    let (closed, event) = last_text
        .project(&id, Cursor::new(3), terminal.clone())?
        .ok_or(RuntimeError::InvalidIdentifier)?;
    assert!(matches!(
        event,
        Event::Message(Observed {
            value: MessageEvent::Closed(_),
            ..
        })
    ));
    let (_, settlement) = Position::decode(&closed)?
        .project(&id, Cursor::new(3), terminal)?
        .ok_or(RuntimeError::InvalidIdentifier)?;
    assert!(matches!(
        settlement,
        Event::Execution(ExecutionObservationPayload {
            observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
                outcome: ExecutionOutcome::Failed {
                    code: ErrorCode::Standard(StandardErrorCode::Indeterminate),
                    retryable: false,
                    ..
                }
            }),
            ..
        })
    ));
    Ok(())
}
