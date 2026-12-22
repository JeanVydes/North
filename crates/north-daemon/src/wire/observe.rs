//! Deterministic projection. A cursor can stop between two wire observations
//! derived from one immutable host record, without consuming the record twice.

use super::{
    OperationGate,
    host::{execution_id, failure},
};
use norte::StreamEvent;
use north_runtime::{Cursor, Observation, Outcome, Owner, Store, supervisor::ObservationReader};
use raep_ports::{ExecutionObservationPort, ObservationCursor, RuntimeError, RuntimeFuture};
use raep_types::{
    ContentPart, ErrorCode, Event, ExecutionId, ExecutionLifecycle, ExecutionObservation,
    ExecutionObservationPayload, ExecutionOutcome, MessageEvent, MessageId, Observed, PartAdded,
    PartDelta, StandardErrorCode,
};
use std::{num::NonZeroU64, sync::Arc};

#[derive(Clone, Copy)]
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
        &self,
        id: &ExecutionId,
        next: Cursor,
        item: Observation,
    ) -> Result<Option<(ObservationCursor, Event)>, RuntimeError> {
        let (cursor, progress, event) = match (item, self.progress) {
            (Observation::Started, Progress::BeforeText) => (
                next,
                Progress::BeforeText,
                lifecycle(id, ExecutionLifecycle::Active),
            ),
            (Observation::Inference(native), _) => {
                let text = match *native {
                    StreamEvent::TextDelta { text, .. } => text,
                    StreamEvent::Part {
                        part: norte::Part::Text(part),
                        ..
                    } => part.text,
                    _ => return Ok(None),
                };
                if text.is_empty() {
                    return Ok(None);
                }
                return self.project_text(id, next, text).map(Some);
            }
            (Observation::Terminal(_), Progress::Appending(_)) => (
                self.cursor,
                Progress::Closed,
                visible(id, MessageEvent::Closed(message_id(id)?)),
            ),
            (Observation::Terminal(outcome), Progress::Closed | Progress::BeforeText) => {
                let phase = ExecutionLifecycle::Settled {
                    outcome: settlement(outcome),
                };
                (next, Progress::Settled, lifecycle(id, phase))
            }
            _ => return Err(RuntimeError::InvalidIdentifier),
        };
        Self { cursor, progress }.emit(event).map(Some)
    }

    fn project_text(
        &self,
        id: &ExecutionId,
        next: Cursor,
        text: String,
    ) -> Result<(ObservationCursor, Event), RuntimeError> {
        let message = message_id(id)?;
        if matches!(self.progress, Progress::BeforeText) {
            let opened = Self {
                cursor: self.cursor,
                progress: Progress::Opened,
            };
            return opened.emit(visible(id, MessageEvent::Opened(message)));
        }
        let offset = match self.progress {
            Progress::Opened => None,
            Progress::Appending(offset) => Some(offset),
            _ => return Err(RuntimeError::InvalidIdentifier),
        };
        let (length, part) = fragment(message, text, offset)?;
        Self {
            cursor: next,
            progress: Progress::Appending(length),
        }
        .emit(visible(id, part))
    }
}

fn message_id(id: &ExecutionId) -> Result<MessageId, RuntimeError> {
    MessageId::new(id.as_str()).map_err(|_| RuntimeError::InvalidIdentifier)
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

pub(crate) struct Observations<S: Store> {
    owner: Owner,
    reader: ObservationReader<S>,
    gate: Arc<OperationGate>,
}

impl<S: Store> Observations<S> {
    pub(crate) fn new(
        owner: Owner,
        reader: ObservationReader<S>,
        gate: Arc<OperationGate>,
    ) -> Self {
        Self {
            owner,
            reader,
            gate,
        }
    }
}

impl<S: Store + Send + Sync + 'static> ExecutionObservationPort for Observations<S> {
    fn next<'a>(
        &'a self,
        id: &'a ExecutionId,
        after: Option<&'a ObservationCursor>,
    ) -> RuntimeFuture<'a, Option<(ObservationCursor, Event)>> {
        Box::pin(async move {
            let _operation = self.gate.enter()?;
            let Some(token) = after else {
                let start = Position {
                    cursor: Cursor::new(0),
                    progress: Progress::BeforeText,
                };
                return start
                    .emit(lifecycle(id, ExecutionLifecycle::Admitted))
                    .map(Some);
            };
            let mut position = Position::decode(token)?;
            if matches!(position.progress, Progress::Settled) {
                return Ok(None);
            }
            let execution = execution_id(id)?;
            // Hiding a native event advances only the private host cursor.
            // It does not create a RAEP frame, delivery position or ACK.
            for _ in 0..=16_384 {
                let Some((next, item)) = self
                    .reader
                    .next(&self.owner, &execution, position.cursor)
                    .await
                    .map_err(|error| failure(&error))?
                else {
                    return Ok(None);
                };
                if let Some(event) = position.project(id, next, item)? {
                    return Ok(Some(event));
                }
                position.cursor = next;
                tokio::task::coop::consume_budget().await;
            }
            Err(RuntimeError::OutcomeUnknown {
                message: "observation projection exhausted".into(),
            })
        })
    }
}

#[cfg(test)]
#[path = "../../tests/private/observe.rs"]
mod tests;
