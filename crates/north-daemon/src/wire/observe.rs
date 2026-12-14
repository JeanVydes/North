//! Deterministic projection. A cursor can stop between two wire observations
//! derived from one immutable host record, without consuming the record twice.

use super::{
    Host,
    host::{execution_id, failure},
};
use north_runtime::{Cursor, Observation, Outcome};
use raep_ports::{ExecutionObservationPort, ObservationCursor, RuntimeError, RuntimeFuture};
use raep_types::{
    ContentPart, ErrorCode, Event, ExecutionId, ExecutionLifecycle, ExecutionObservation,
    ExecutionObservationPayload, ExecutionOutcome, MessageEvent, MessageId, Observed, PartAdded,
    PartDelta, StandardErrorCode,
};
use std::num::NonZeroU64;

enum Progress {
    BeforeText,
    Opened,
    Appending(NonZeroU64),
    Closed,
    Settled,
}

struct Position {
    cursor: Cursor,
    progress: Progress,
}

impl Position {
    fn decode(token: &ObservationCursor) -> Result<Self, RuntimeError> {
        let (index, marker) = token
            .as_str()
            .split_once(':')
            .ok_or(RuntimeError::InvalidIdentifier)?;
        let cursor = Cursor::new(index.parse().map_err(|_| RuntimeError::InvalidIdentifier)?);
        let progress = match marker {
            "ready" => Progress::BeforeText,
            "open" => Progress::Opened,
            "closed" => Progress::Closed,
            "done" => Progress::Settled,
            bytes => {
                Progress::Appending(bytes.parse().map_err(|_| RuntimeError::InvalidIdentifier)?)
            }
        };
        Ok(Self { cursor, progress })
    }

    fn emit(self, event: Event) -> Result<(ObservationCursor, Event), RuntimeError> {
        let marker = match self.progress {
            Progress::BeforeText => "ready".into(),
            Progress::Opened => "open".into(),
            Progress::Appending(bytes) => bytes.to_string(),
            Progress::Closed => "closed".into(),
            Progress::Settled => "done".into(),
        };
        Ok((
            ObservationCursor::new(format!("{}:{marker}", self.cursor.get()))?,
            event,
        ))
    }

    fn project(
        self,
        id: &ExecutionId,
        next: Cursor,
        item: Observation,
    ) -> Result<(ObservationCursor, Event), RuntimeError> {
        let message = MessageId::new(id.as_str()).map_err(|_| RuntimeError::InvalidIdentifier)?;
        let (cursor, progress, event) = match (item, self.progress) {
            (Observation::Started, Progress::BeforeText) => (
                next,
                Progress::BeforeText,
                lifecycle(id, ExecutionLifecycle::Active),
            ),
            (Observation::Text(_), Progress::BeforeText) => (
                self.cursor,
                Progress::Opened,
                visible(id, MessageEvent::Opened(message)),
            ),
            (Observation::Text(delta), Progress::Opened) => {
                let (length, part) = fragment(message, delta.into_string(), None)?;
                (next, Progress::Appending(length), visible(id, part))
            }
            (Observation::Text(delta), Progress::Appending(bytes)) => {
                let (length, part) = fragment(message, delta.into_string(), Some(bytes))?;
                (next, Progress::Appending(length), visible(id, part))
            }
            (Observation::Terminal(_), Progress::Appending(_)) => (
                self.cursor,
                Progress::Closed,
                visible(id, MessageEvent::Closed(message)),
            ),
            (Observation::Terminal(outcome), Progress::Closed | Progress::BeforeText) => {
                let phase = ExecutionLifecycle::Settled {
                    outcome: settlement(outcome),
                };
                (next, Progress::Settled, lifecycle(id, phase))
            }
            _ => return Err(RuntimeError::InvalidIdentifier),
        };
        Self { cursor, progress }.emit(event)
    }
}

fn advance(offset: u64, text: &str) -> Result<NonZeroU64, RuntimeError> {
    u64::try_from(text.len())
        .ok()
        .and_then(|n| offset.checked_add(n))
        .and_then(NonZeroU64::new)
        .ok_or(RuntimeError::InvalidIdentifier)
}

fn fragment(
    message: MessageId,
    text: String,
    prior: Option<NonZeroU64>,
) -> Result<(NonZeroU64, MessageEvent), RuntimeError> {
    let length = advance(prior.map_or(0, NonZeroU64::get), &text)?;
    let part = match prior {
        None => MessageEvent::PartAdded(PartAdded {
            message,
            index: 0,
            part: ContentPart::Text(text),
        }),
        Some(bytes) => MessageEvent::PartDelta(PartDelta {
            message,
            index: 0,
            offset: bytes.get(),
            text,
        }),
    };
    Ok((length, part))
}

fn lifecycle(id: &ExecutionId, phase: ExecutionLifecycle) -> Event {
    Event::Execution(ExecutionObservationPayload {
        execution_id: id.clone(),
        observation: ExecutionObservation::Lifecycle(phase),
    })
}

fn visible(id: &ExecutionId, value: MessageEvent) -> Event {
    Event::Message(Observed {
        execution: id.clone(),
        value,
    })
}

fn settlement(outcome: Outcome) -> ExecutionOutcome {
    match outcome {
        Outcome::Completed => ExecutionOutcome::Completed { stop_reason: None },
        Outcome::Cancelled => ExecutionOutcome::Cancelled,
        Outcome::Failed => ExecutionOutcome::Failed {
            code: ErrorCode::Standard(StandardErrorCode::BackendFailure),
            message: "inference failed".into(),
            retryable: false,
        },
        Outcome::Indeterminate => ExecutionOutcome::Failed {
            code: ErrorCode::Standard(StandardErrorCode::Indeterminate),
            message: "outcome could not be confirmed".into(),
            retryable: false,
        },
    }
}

impl ExecutionObservationPort for Host {
    fn next<'a>(
        &'a self,
        id: &'a ExecutionId,
        after: Option<&'a ObservationCursor>,
    ) -> RuntimeFuture<'a, Option<(ObservationCursor, Event)>> {
        Box::pin(async move {
            let Some(token) = after else {
                let start = Position {
                    cursor: Cursor::new(0),
                    progress: Progress::BeforeText,
                };
                return start
                    .emit(lifecycle(id, ExecutionLifecycle::Admitted))
                    .map(Some);
            };
            let position = Position::decode(token)?;
            if matches!(position.progress, Progress::Settled) {
                return Ok(None);
            }
            let row = self
                .supervisor
                .next(&self.owner, &execution_id(id)?, position.cursor)
                .await
                .map_err(|error| failure(&error))?;
            row.map(|(next, item)| position.project(id, next, item))
                .transpose()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use north_runtime::Delta;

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
        let first = Observation::Text(Delta::new("é")?);
        let (opened, event) = ready().project(&id, Cursor::new(2), first.clone())?;
        assert!(matches!(
            event,
            Event::Message(Observed {
                value: MessageEvent::Opened(_),
                ..
            })
        ));
        let (added, part) =
            Position::decode(&opened)?.project(&id, Cursor::new(2), first.clone())?;
        assert_eq!(
            Position::decode(&opened)?.project(&id, Cursor::new(2), first)?,
            (added.clone(), part)
        );
        let (_, event) = Position::decode(&added)?.project(
            &id,
            Cursor::new(3),
            Observation::Text(Delta::new("!")?),
        )?;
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
        let (closed, event) = last_text.project(&id, Cursor::new(3), terminal.clone())?;
        assert!(matches!(
            event,
            Event::Message(Observed {
                value: MessageEvent::Closed(_),
                ..
            })
        ));
        let (_, settlement) = Position::decode(&closed)?.project(&id, Cursor::new(3), terminal)?;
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
}
