//! Exposure and lifecycle policy tests.
use super::*;

#[test]
fn reasoning_visibility_gates_deltas_across_resume() -> Result<(), Box<dyn std::error::Error>> {
    let id = ExecutionId::generate();
    let mut position = opened();
    let redacted = position.project(
        &id,
        Cursor::new(3),
        native(StreamEvent::ReasoningStart {
            index: 1,
            visibility: ReasoningVisibility::Redacted,
        }),
    )?;
    assert!(redacted.is_none());
    let delta = position.project(
        &id,
        Cursor::new(4),
        native(StreamEvent::ReasoningDelta {
            index: 1,
            text: "hidden".into(),
        }),
    )?;
    assert!(delta.is_none());

    let (token, started) = opened()
        .project(
            &id,
            Cursor::new(3),
            native(StreamEvent::ReasoningStart {
                index: 1,
                visibility: ReasoningVisibility::Full,
            }),
        )?
        .ok_or("missing visible reasoning start")?;
    assert_eq!(token.as_str(), "3:open:r1F");
    assert!(matches!(
        started,
        Event::Message(Observed {
            value: NorthMessageEvent::Stream(StreamEvent::ReasoningStart { .. }),
            ..
        })
    ));
    let mut resumed = Position::decode(&token)?;
    let delta = resumed
        .project(
            &id,
            Cursor::new(4),
            native(StreamEvent::ReasoningDelta {
                index: 1,
                text: "shown".into(),
            }),
        )?
        .ok_or("missing visible reasoning delta")?;
    assert!(matches!(
        delta.1,
        Event::Message(Observed {
            value: NorthMessageEvent::Stream(StreamEvent::ReasoningDelta { text, .. }),
            ..
        }) if text == "shown"
    ));
    Ok(())
}

#[test]
fn whole_parts_are_sanitized_before_forwarding() -> Result<(), Box<dyn std::error::Error>> {
    let id = ExecutionId::generate();
    let token = ContinuityToken::new(
        WireFamily::new("test.wire")?,
        ContinuityScope::Any,
        1,
        vec![9],
    );
    let dirty = Part::Text(TextPart {
        text: "hi".into(),
        citations: vec![],
        continuity: Some(token),
    });
    let (forwarded_token, event) = opened()
        .project(
            &id,
            Cursor::new(3),
            native(StreamEvent::Part {
                index: 0,
                part: dirty,
            }),
        )?
        .ok_or("missing sanitized part")?;
    assert_eq!(forwarded_token.as_str(), "3:open");
    assert_eq!(
        event,
        visible(
            &id,
            NorthMessageEvent::Stream(StreamEvent::Part {
                index: 0,
                part: Part::Text(TextPart {
                    text: "hi".into(),
                    citations: vec![],
                    continuity: None,
                }),
            })
        )
    );
    let redacted = opened().project(
        &id,
        Cursor::new(3),
        native(StreamEvent::Part {
            index: 1,
            part: Part::Reasoning(norte_core::ReasoningPart {
                visibility: ReasoningVisibility::Redacted,
                text: String::new(),
                continuity: None,
            }),
        }),
    )?;
    assert!(redacted.is_none());
    Ok(())
}

#[test]
fn usage_is_published_on_the_usage_event_at_any_progress() -> Result<(), Box<dyn std::error::Error>>
{
    let id = ExecutionId::generate();
    let mut usage = Usage::default();
    usage.input_tokens = Some(11);
    for (mut position, marker) in [(ready(), "3:ready"), (opened(), "3:open")] {
        let (token, event) = position
            .project(
                &id,
                Cursor::new(3),
                native(StreamEvent::Usage(usage.clone())),
            )?
            .ok_or("missing usage")?;
        assert_eq!(token.as_str(), marker);
        assert!(matches!(
            event,
            Event::Usage(Observed { value, .. }) if value.input_tokens == Some(11)
        ));
    }
    Ok(())
}

#[test]
fn uncertain_settlement_is_not_a_retryable_failure() -> Result<(), RuntimeError> {
    let id = ExecutionId::generate();
    let terminal = Observation::Terminal(Outcome::Indeterminate);
    let (closed, event) = opened()
        .project(&id, Cursor::new(3), terminal.clone())?
        .ok_or(RuntimeError::InvalidIdentifier)?;
    assert!(matches!(
        event,
        Event::Message(Observed {
            value: NorthMessageEvent::Closed(_),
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

#[test]
fn unknown_reasoning_delta_is_withheld() -> Result<(), Box<dyn std::error::Error>> {
    let id = ExecutionId::generate();
    let projected = opened().project(
        &id,
        Cursor::new(3),
        native(StreamEvent::ReasoningDelta {
            index: 7,
            text: "unknown visibility".into(),
        }),
    )?;
    assert!(projected.is_none());
    Ok(())
}

#[test]
fn nested_restricted_reasoning_is_withheld() -> Result<(), Box<dyn std::error::Error>> {
    let id = ExecutionId::generate();
    let nested = Part::ToolResult(ToolResultPart {
        call_id: CallId::new(),
        parts: vec![
            Part::Text(TextPart::new("visible")),
            Part::Reasoning(ReasoningPart {
                visibility: ReasoningVisibility::Redacted,
                text: "secret nested".into(),
                continuity: None,
            }),
        ],
        structured: None,
        is_error: false,
    });
    let (_, event) = opened()
        .project(
            &id,
            Cursor::new(3),
            native(StreamEvent::Part {
                index: 0,
                part: nested,
            }),
        )?
        .ok_or("missing sanitized tool result")?;
    let Event::Message(Observed {
        value: NorthMessageEvent::Stream(StreamEvent::Part { part, .. }),
        ..
    }) = event
    else {
        return Err("expected part event".into());
    };
    let Part::ToolResult(result) = part else {
        return Err("expected tool result".into());
    };
    assert_eq!(result.parts.len(), 1);
    assert!(matches!(
        result.parts.first(),
        Some(Part::Text(part)) if part.text == "visible"
    ));
    Ok(())
}
