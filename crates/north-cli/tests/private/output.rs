//! Unit tests for CLI presentation and terminal outcome sanitization.

use super::{
    ContentPart, Error, ErrorCode, Event, ExecutionOutcome, MessageEvent, StandardErrorCode,
    present, status,
};
use raep_types::{ExecutionId, MessageId, Observed, PartAdded};
use std::io;

fn event(text: &str) -> Event {
    Event::Message(Observed {
        execution: ExecutionId::generate(),
        value: MessageEvent::PartAdded(PartAdded {
            message: MessageId::generate(),
            index: 0,
            part: ContentPart::Text(text.into()),
        }),
    })
}

#[tokio::test]
async fn stdout_accepts_text_but_not_terminal_commands() {
    let mut observed = Vec::new();
    let text = "¿Qué tal?\n";
    assert!(matches!(
        present::<io::Error>(&event(text), &mut observed).await,
        Ok(None)
    ));
    assert!(matches!(
        present::<io::Error>(&event("\u{1b}[2J"), &mut observed).await,
        Err(Error::ControlCharacter)
    ));
    assert_eq!(observed, text.as_bytes());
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
