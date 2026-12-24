//! Deterministic projection. A cursor can stop between two wire observations
//! derived from one immutable host record, without consuming the record twice.
//!
//! Exposure policy (explicit, applied here and nowhere else): the remote
//! observer receives message content, not provider internals. Usage is
//! published on RAEP's dedicated usage event. Continuity fragments,
//! response metadata (provider request/response/conversation ids),
//! logprobs and safety ratings are withheld — they are host-internal
//! replay and diagnostics material, and a record carrying only withheld
//! material advances the private cursor without producing a frame.
//! Reasoning is forwarded only at `Full`/`Summary` visibility; at
//! `Redacted`/`Omitted` visibility both its start and its deltas are
//! withheld. Whole parts are forwarded with embedded continuity tokens
//! stripped, recursively. Everything else — text, refusal, tool-call,
//! media, provider-tool, citation and finish events — is forwarded
//! verbatim, so authorized observation never needs to guess which
//! native events existed.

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
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Progress {
    BeforeMessage,
    Opened,
    Closed,
    Settled,
}

struct Position {
    cursor: Cursor,
    progress: Progress,
    /// Reasoning visibility by part index for the open message, carried
    /// in the cursor token so a resumed projection keeps the policy.
    reasoning: BTreeMap<u32, norte_core::ReasoningVisibility>,
}

impl Position {
    fn decode(token: &ObservationCursor) -> Result<Self, RuntimeError> {
        let (index, marker) = token
            .as_str()
            .split_once(':')
            .ok_or(RuntimeError::InvalidIdentifier)?;
        let cursor = Cursor::new(index.parse().map_err(|_| RuntimeError::InvalidIdentifier)?);
        let (progress, reasoning) = match marker {
            "ready" => (Progress::BeforeMessage, BTreeMap::new()),
            "open" => (Progress::Opened, BTreeMap::new()),
            "closed" => (Progress::Closed, BTreeMap::new()),
            "done" => (Progress::Settled, BTreeMap::new()),
            rest => {
                let Some(encoded) = rest.strip_prefix("open:r") else {
                    return Err(RuntimeError::InvalidIdentifier);
                };
                let mut reasoning = BTreeMap::new();
                for pair in encoded.split(',') {
                    let (digits, code) = pair.split_at(pair.len().saturating_sub(1));
                    let visibility = match code {
                        "F" => norte_core::ReasoningVisibility::Full,
                        "S" => norte_core::ReasoningVisibility::Summary,
                        "R" => norte_core::ReasoningVisibility::Redacted,
                        _ => return Err(RuntimeError::InvalidIdentifier),
                    };
                    let index: u32 = digits
                        .parse()
                        .map_err(|_| RuntimeError::InvalidIdentifier)?;
                    reasoning.insert(index, visibility);
                }
                (Progress::Opened, reasoning)
            }
        };
        Ok(Self {
            cursor,
            progress,
            reasoning,
        })
    }

    fn token(&self, cursor: Cursor) -> Result<ObservationCursor, RuntimeError> {
        self.token_with(self.progress, cursor)
    }

    fn token_with(
        &self,
        progress: Progress,
        cursor: Cursor,
    ) -> Result<ObservationCursor, RuntimeError> {
        let marker = match progress {
            Progress::BeforeMessage => "ready".to_owned(),
            Progress::Closed => "closed".to_owned(),
            Progress::Settled => "done".to_owned(),
            Progress::Opened => {
                if self.reasoning.is_empty() {
                    "open".to_owned()
                } else {
                    let pairs: Vec<String> = self
                        .reasoning
                        .iter()
                        .map(|(index, visibility)| {
                            let code = match visibility {
                                norte_core::ReasoningVisibility::Full => "F",
                                norte_core::ReasoningVisibility::Summary => "S",
                                _ => "R",
                            };
                            format!("{index}{code}")
                        })
                        .collect();
                    format!("open:r{}", pairs.join(","))
                }
            }
        };
        ObservationCursor::new(format!("{}:{marker}", cursor.get()))
    }

    fn project(
        &mut self,
        id: &ExecutionId,
        next: Cursor,
        item: Observation,
    ) -> Result<Option<(ObservationCursor, Event<NorthDomain>)>, RuntimeError> {
        match item {
            Observation::Started if self.progress == Progress::BeforeMessage => Ok(Some((
                self.token(next)?,
                lifecycle(id, ExecutionLifecycle::Active),
            ))),
            Observation::Inference(native) => self.project_native(id, next, *native),
            Observation::Terminal(_) if self.progress == Progress::Opened => Ok(Some((
                self.token_at(Progress::Closed, self.cursor)?,
                visible(id, NorthMessageEvent::Closed(message_id(id)?)),
            ))),
            Observation::Terminal(outcome)
                if matches!(self.progress, Progress::Closed | Progress::BeforeMessage) =>
            {
                let phase = ExecutionLifecycle::Settled {
                    outcome: settlement(outcome),
                };
                Ok(Some((
                    self.token_at(Progress::Settled, next)?,
                    lifecycle(id, phase),
                )))
            }
            _ => Err(RuntimeError::InvalidIdentifier),
        }
    }

    fn token_at(
        &self,
        progress: Progress,
        cursor: Cursor,
    ) -> Result<ObservationCursor, RuntimeError> {
        self.token_with(progress, cursor)
    }

    fn project_native(
        &mut self,
        id: &ExecutionId,
        next: Cursor,
        event: StreamEvent,
    ) -> Result<Option<(ObservationCursor, Event<NorthDomain>)>, RuntimeError> {
        match event {
            StreamEvent::Usage(usage) => Ok(Some((
                self.token(next)?,
                Event::Usage(Observed {
                    execution: id.clone(),
                    value: usage,
                }),
            ))),
            StreamEvent::Continuity { .. }
            | StreamEvent::ResponseMetadata { .. }
            | StreamEvent::Logprobs { .. }
            | StreamEvent::SafetyRatings { .. } => Ok(None),
            StreamEvent::ReasoningStart { index, visibility } => {
                self.reasoning.insert(index, visibility);
                if matches!(
                    visibility,
                    norte_core::ReasoningVisibility::Full
                        | norte_core::ReasoningVisibility::Summary
                ) {
                    self.forward(id, next, StreamEvent::ReasoningStart { index, visibility })
                } else {
                    Ok(None)
                }
            }
            StreamEvent::ReasoningDelta { index, .. }
                if matches!(
                    self.reasoning.get(&index),
                    Some(
                        norte_core::ReasoningVisibility::Redacted
                            | norte_core::ReasoningVisibility::Omitted
                    )
                ) =>
            {
                Ok(None)
            }
            StreamEvent::Part { index, part } => {
                let part = sanitized(part);
                if matches!(
                    &part,
                    norte::Part::Reasoning(part)
                        if matches!(
                            part.visibility,
                            norte_core::ReasoningVisibility::Redacted
                                | norte_core::ReasoningVisibility::Omitted
                        )
                ) {
                    return Ok(None);
                }
                self.forward(id, next, StreamEvent::Part { index, part })
            }
            other => self.forward(id, next, other),
        }
    }

    fn forward(
        &self,
        id: &ExecutionId,
        next: Cursor,
        event: StreamEvent,
    ) -> Result<Option<(ObservationCursor, Event<NorthDomain>)>, RuntimeError> {
        match self.progress {
            Progress::BeforeMessage => Ok(Some((
                self.token_with(Progress::Opened, self.cursor)?,
                visible(id, NorthMessageEvent::Opened(message_id(id)?)),
            ))),
            Progress::Opened => Ok(Some((
                self.token(next)?,
                visible(id, NorthMessageEvent::Stream(event)),
            ))),
            Progress::Closed | Progress::Settled => Err(RuntimeError::InvalidIdentifier),
        }
    }
}

/// Removes embedded continuity tokens from a whole part, recursively for
/// tool results. Continuity material is host-internal replay state and
/// never crosses the remote boundary inside a part.
fn sanitized(part: norte::Part) -> norte::Part {
    match part {
        norte::Part::Text(mut part) => {
            part.continuity = None;
            norte::Part::Text(part)
        }
        norte::Part::Reasoning(mut part) => {
            part.continuity = None;
            norte::Part::Reasoning(part)
        }
        norte::Part::ToolCall(mut part) => {
            part.continuity = None;
            norte::Part::ToolCall(part)
        }
        norte::Part::ProviderToolCall(mut part) => {
            part.continuity = None;
            norte::Part::ProviderToolCall(part)
        }
        norte::Part::ProviderToolResult(mut part) => {
            part.continuity = None;
            norte::Part::ProviderToolResult(part)
        }
        norte::Part::ToolResult(mut part) => {
            part.parts = part.parts.into_iter().map(sanitized).collect();
            norte::Part::ToolResult(part)
        }
        other => other,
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
                    reasoning: BTreeMap::new(),
                };
                let admitted = start.token(Cursor::new(0))?;
                return Ok(Some((
                    admitted,
                    lifecycle(id, ExecutionLifecycle::Admitted),
                )));
            };
            let mut position = Position::decode(token)?;
            if position.progress == Progress::Settled {
                return Ok(None);
            }
            let execution = execution_id(id)?;
            // Withheld native events advance only the private host
            // cursor (and the in-memory reasoning-visibility state);
            // every other record produces exactly one wire observation.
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
