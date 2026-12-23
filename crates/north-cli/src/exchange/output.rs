//! Explicit catalog output is separate from streamed prompt text and error diagnostics.
use super::{Error, MAX_OUTPUT_BYTES};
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
    let line = serde_json::to_string(discovery).map_err(|_| Error::Protocol)?;
    json_line(&line, output).await
}

pub(super) async fn json_line<E: std::error::Error + 'static>(
    line: &str,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<E>> {
    if line.len() >= MAX_OUTPUT_BYTES {
        return Err(Error::Limit);
    }
    if line.chars().any(char::is_control) {
        return Err(Error::ControlCharacter);
    }
    output.write_all(line.as_bytes()).await?;
    output.write_all(b"\n").await?;
    output.flush().await?;
    Ok(())
}

pub(super) async fn event_line<E: std::error::Error + 'static>(
    envelope: &raep_types::Envelope<raep_types::Event>,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<E>> {
    let line = serde_json::to_string(envelope).map_err(|_| Error::Protocol)?;
    json_line(&line, output).await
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
#[path = "../../tests/private/output.rs"]
mod tests;
