//! Deterministic projection. A cursor can stop between two wire observations
//! derived from one immutable host record, without consuming the record twice.
//!
//! Every native inference event is forwarded verbatim as a
//! [`NorthMessageEvent::Stream`] value — text, reasoning, refusal,
//! tool-call, media, provider-tool, citation, continuity and metadata
//! events alike. Usage is published on RAEP's dedicated usage event
//! instead. Nothing is hidden: an unrecognized native event still
//! advances the stream rather than being dropped or failing the walk.

use super::{
    OperationGate,
    host::{execution_id, failure},
};
use norte::StreamEvent;
use north_domain::{NorthDomain, NorthMessageEvent, NorthMessageId};
use north_runtime::{Cursor, Observation, Outcome, Owner, Store, supervisor::ObservationReader};
use raep_ports::{ExecutionObservationPort, ObservationCursor, RuntimeError, RuntimeFuture};
use raep_types::{
    ErrorCode, Event, ExecutionId, ExecutionLifecycle, ExecutionObservation,
    ExecutionObservationPayload, ExecutionOutcome, Observed, StandardErrorCode,
};
use std::sync::Arc;

#[derive(Clone, Copy)]
enum Progress {
    BeforeMessage,
    Opened,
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
            "ready" => Progress::BeforeMessage,
            "open" => Progress::Opened,
            "closed" => Progress::Closed,
            "done" => Progress::Settled,
            _ => return Err(RuntimeError::InvalidIdentifier),
        };
        Ok(Self { cursor, progress })
    }

    fn emit(
        self,
        event: Event<NorthDomain>,
    ) -> Result<(ObservationCursor, Event<NorthDomain>), RuntimeError> {
        let marker = match self.progress {
            Progress::BeforeMessage => "ready",
            Progress::Opened => "open",
            Progress::Closed => "closed",
            Progress::Settled => "done",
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
    ) -> Result<Option<(ObservationCursor, Event<NorthDomain>)>, RuntimeError> {
        let (cursor, progress, event) = match (item, self.progress) {
            (Observation::Started, Progress::BeforeMessage) => (
                next,
                Progress::BeforeMessage,
                lifecycle(id, ExecutionLifecycle::Active),
            ),
            (Observation::Inference(native), _) => {
                return self.project_native(id, next, *native).map(Some);
            }
            (Observation::Terminal(_), Progress::Opened) => (
                self.cursor,
                Progress::Closed,
                visible(id, NorthMessageEvent::Closed(message_id(id)?)),
            ),
            (Observation::Terminal(outcome), Progress::Closed | Progress::BeforeMessage) => {
                let phase = ExecutionLifecycle::Settled {
                    outcome: settlement(outcome),
                };
                (next, Progress::Settled, lifecycle(id, phase))
            }
            _ => return Err(RuntimeError::InvalidIdentifier),
        };
        Self { cursor, progress }.emit(event).map(Some)
    }

    fn project_native(
        &self,
        id: &ExecutionId,
        next: Cursor,
        event: StreamEvent,
    ) -> Result<(ObservationCursor, Event<NorthDomain>), RuntimeError> {
        if let StreamEvent::Usage(usage) = event {
            return Self {
                cursor: next,
                progress: self.progress,
            }
            .emit(Event::Usage(Observed {
                execution: id.clone(),
                value: usage,
            }));
        }
        match self.progress {
            Progress::BeforeMessage => Self {
                cursor: self.cursor,
                progress: Progress::Opened,
            }
            .emit(visible(id, NorthMessageEvent::Opened(message_id(id)?))),
            Progress::Opened => Self {
                cursor: next,
                progress: Progress::Opened,
            }
            .emit(visible(id, NorthMessageEvent::Stream(event))),
            Progress::Closed | Progress::Settled => Err(RuntimeError::InvalidIdentifier),
        }
    }
}

fn message_id(id: &ExecutionId) -> Result<NorthMessageId, RuntimeError> {
    NorthMessageId::new(id.as_str()).map_err(|_| RuntimeError::InvalidIdentifier)
}

fn lifecycle(id: &ExecutionId, phase: ExecutionLifecycle) -> Event<NorthDomain> {
    Event::Execution(ExecutionObservationPayload {
        execution_id: id.clone(),
        observation: ExecutionObservation::Lifecycle(phase),
    })
}

fn visible(id: &ExecutionId, value: NorthMessageEvent) -> Event<NorthDomain> {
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

impl<S: Store + Send + Sync + 'static> ExecutionObservationPort<NorthDomain> for Observations<S> {
    fn next<'a>(
        &'a self,
        id: &'a ExecutionId,
        after: Option<&'a ObservationCursor>,
    ) -> RuntimeFuture<'a, Option<(ObservationCursor, Event<NorthDomain>)>> {
        Box::pin(async move {
            let _operation = self.gate.enter()?;
            let Some(token) = after else {
                let start = Position {
                    cursor: Cursor::new(0),
                    progress: Progress::BeforeMessage,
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
            // Every native event becomes exactly one wire observation.
            // The loop only guards the theoretical empty-projection case;
            // the cursor never advances past a record without emitting it.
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
