//! Unit tests for CLI prompt presentation and terminal outcome sanitization.

use super::{Error, ErrorCode, Event, ExecutionOutcome, StandardErrorCode, present, status};
use north_domain::{ExecutionId, NorthMessageEvent, Observed, Part, StreamEvent, TextPart};
use std::io;

fn event(value: StreamEvent) -> Event {
    Event::Message(Observed {
        execution: ExecutionId::generate(),
        value: NorthMessageEvent::Stream(value),
    })
}

#[tokio::test]
async fn stdout_accepts_text_but_not_terminal_commands() {
    let mut observed = Vec::new();
    let text = "¿Qué tal?\n";
    assert!(matches!(
        present::<io::Error>(
            &event(StreamEvent::TextDelta {
                index: 0,
                text: text.into(),
            }),
            &mut observed
        )
        .await,
        Ok(None)
    ));
    assert!(matches!(
        present::<io::Error>(
            &event(StreamEvent::TextDelta {
                index: 0,
                text: "\u{1b}[2J".into(),
            }),
            &mut observed
        )
        .await,
        Err(Error::ControlCharacter)
    ));
    assert_eq!(observed, text.as_bytes());
}

#[tokio::test]
async fn stdout_prints_whole_text_and_refusal_parts() {
    let mut observed = Vec::new();
    assert!(matches!(
        present::<io::Error>(
            &event(StreamEvent::Part {
                index: 1,
                part: Part::Text(TextPart::new("whole")),
            }),
            &mut observed
        )
        .await,
        Ok(None)
    ));
    assert!(matches!(
        present::<io::Error>(
            &event(StreamEvent::RefusalDelta {
                index: 2,
                text: "refused".into(),
            }),
            &mut observed
        )
        .await,
        Ok(None)
    ));
    assert_eq!(observed, b"wholerefused");
}

#[tokio::test]
async fn non_text_native_events_are_not_terminal_text() {
    let mut observed = Vec::new();
    for value in [
        StreamEvent::ReasoningDelta {
            index: 0,
            text: "private".into(),
        },
        StreamEvent::ToolCallDone { index: 1 },
        StreamEvent::TextStart { index: 2 },
    ] {
        assert!(matches!(
            present::<io::Error>(&event(value), &mut observed).await,
            Ok(None)
        ));
    }
    assert_eq!(observed, b"");
}

#[test]
fn terminal_failure_discards_remote_diagnostics_and_retry_hint() {
    let outcome = ExecutionOutcome::Failed {
        code: ErrorCode::Standard(StandardErrorCode::Indeterminate),
        message: "private diagnostic".into(),
        retryable: true,
    };
    assert!(matches!(
        status::<io::Error>(&outcome),
        Err(Error::Indeterminate)
    ));
    assert!(matches!(
        status::<io::Error>(&ExecutionOutcome::Cancelled),
        Err(Error::Cancelled)
    ));
    assert!(status::<io::Error>(&ExecutionOutcome::Completed { stop_reason: None }).is_ok());
}
