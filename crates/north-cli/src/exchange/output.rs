//! Explicit catalog output is separate from streamed prompt text and error diagnostics.
use super::Error;
use raep_types::{
    ContentPart, ErrorCode, Event, ExecutionObservation, ExecutionOutcome, MessageEvent,
    StandardErrorCode,
};
use tokio::io::{AsyncWrite, AsyncWriteExt};

pub(super) async fn catalog<E: std::error::Error + 'static>(
    discovery: &raep_types::DiscoveryResult,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<E>> {
    // Serialize only the public, scoped response, not a connection or envelope.
    let mut line = serde_json::to_string(discovery).map_err(|_| Error::Protocol)?;
    if line.chars().any(char::is_control) {
        return Err(Error::ControlCharacter);
    }
    line.push('\n');
    output.write_all(line.as_bytes()).await?;
    output.flush().await?;
    Ok(())
}

pub(super) fn status<E: std::error::Error + 'static>(
    outcome: &ExecutionOutcome,
) -> Result<(), Error<E>> {
    match outcome {
        ExecutionOutcome::Completed { .. } => Ok(()),
        ExecutionOutcome::Failed {
            code: ErrorCode::Standard(StandardErrorCode::Indeterminate),
            ..
        } => Err(Error::Indeterminate),
        ExecutionOutcome::Failed {
            code: ErrorCode::Standard(code),
            ..
        } => Err(Error::Failed(code.clone())),
        ExecutionOutcome::Failed {
            code: ErrorCode::Extension(_),
            ..
        } => Err(Error::ExtensionFailed),
        ExecutionOutcome::Cancelled => Err(Error::Cancelled),
    }
}

pub(super) async fn present<'a, E: std::error::Error + 'static>(
    event: &'a Event,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<Option<&'a ExecutionOutcome>, Error<E>> {
    let text = match event {
        Event::Message(observed) => match &observed.value {
            MessageEvent::Opened(_) | MessageEvent::Closed(_) => return Ok(None),
            MessageEvent::PartAdded(part) if part.index == 0 => {
                let ContentPart::Text(text) = &part.part else {
                    return Err(Error::Protocol);
                };
                text
            }
            MessageEvent::PartDelta(delta) => &delta.text,
            MessageEvent::PartAdded(_) => return Err(Error::Protocol),
        },
        Event::Execution(phase) => {
            return Ok(match &phase.observation {
                ExecutionObservation::Lifecycle(state) => state.outcome(),
                _ => None,
            });
        }
        Event::Usage(_) => return Ok(None),
        _ => return Err(Error::Protocol),
    };
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
    {
        return Err(Error::ControlCharacter);
    }
    output.write_all(text.as_bytes()).await?;
    output.flush().await?;
    Ok(None)
}

// A terminal may arrive without any message. Only an unfinished message
// contradicts successful delivery; failure can legitimately end mid-message.
pub(super) enum Output {
    Absent,
    Streaming,
    Applied,
}

#[cfg(test)]
mod tests {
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
}
