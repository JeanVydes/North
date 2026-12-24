//! Explicit catalog output is separate from streamed prompt text and error diagnostics.
use super::{Error, MAX_OUTPUT_BYTES};
use north_domain::{
    ErrorCode, Event, ExecutionObservation, ExecutionOutcome, MessageEvent, Part,
    StandardErrorCode, StreamEvent,
};
use std::io;
use tokio::io::{AsyncWrite, AsyncWriteExt};

pub(super) async fn catalog<E: std::error::Error + 'static>(
    discovery: &north_domain::DiscoveryResult,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<E>> {
    // Serialize only the public, scoped response, not a connection or envelope.
    let bytes = serialize_bounded(discovery)?;
    write_line(&bytes, output).await
}

/// Serializes with the output bound applied during encoding, so an
/// oversized value fails before its full representation is allocated
/// beyond the budget (a length check after `to_string` would only
/// report damage already done).
pub(super) fn serialize_bounded<E: std::error::Error + 'static, T: serde::Serialize>(
    value: &T,
) -> Result<Vec<u8>, Error<E>> {
    struct Limited {
        bytes: Vec<u8>,
        exceeded: bool,
    }
    impl std::io::Write for Limited {
        fn write(&mut self, chunk: &[u8]) -> io::Result<usize> {
            if self.bytes.len().saturating_add(chunk.len()) > MAX_OUTPUT_BYTES {
                self.exceeded = true;
                return Err(io::Error::new(io::ErrorKind::WriteZero, "bounded output"));
            }
            self.bytes.extend_from_slice(chunk);
            Ok(chunk.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut writer = Limited {
        bytes: Vec::new(),
        exceeded: false,
    };
    match serde_json::to_writer(&mut writer, value) {
        Ok(()) => Ok(writer.bytes),
        Err(_) if writer.exceeded => Err(Error::Limit),
        Err(_) => Err(Error::Protocol),
    }
}

/// Bounded serialization rendered as one JSON line for small protocol
/// values (operation outcomes), sharing the encoding-time bound.
pub(super) fn json_value<E: std::error::Error + 'static, T: serde::Serialize>(
    value: &T,
) -> Result<String, Error<E>> {
    let bytes = serialize_bounded(value)?;
    String::from_utf8(bytes).map_err(|_| Error::Protocol)
}

async fn write_line<E: std::error::Error + 'static>(
    bytes: &[u8],
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<E>> {
    output.write_all(bytes).await?;
    output.write_all(b"\n").await?;
    output.flush().await?;
    Ok(())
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
    envelope: &north_domain::Envelope<north_domain::Event>,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<E>> {
    let bytes = serialize_bounded(envelope)?;
    write_line(&bytes, output).await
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
            // Prompt output is the model's visible text: text and refusal
            // content (streamed or whole). Every other native event
            // (reasoning, tool calls, media, provider tools, metadata)
            // stays on the wire for `events` but is not terminal text.
            MessageEvent::Stream(event) => match event {
                StreamEvent::TextDelta { text, .. } | StreamEvent::RefusalDelta { text, .. } => {
                    text
                }
                StreamEvent::Part {
                    part: Part::Text(part),
                    ..
                } => &part.text,
                StreamEvent::Part {
                    part: Part::Refusal(part),
                    ..
                } => &part.text,
                _ => return Ok(None),
            },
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
