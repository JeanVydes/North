//! Deterministic North observation position and native event projection.

use norte::StreamEvent;
use north_domain::{NorthDomain, NorthMessageEvent, NorthMessageId};
use north_runtime::{Cursor, Observation, Outcome};
use raep_ports::{ObservationCursor, RuntimeError};
use raep_types::{
    ErrorCode, Event, ExecutionId, ExecutionLifecycle, ExecutionObservation,
    ExecutionObservationPayload, ExecutionOutcome, Observed, StandardErrorCode,
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Progress {
    BeforeMessage,
    Opened,
    Closed,
    Settled,
}

pub(super) struct Position {
    pub(super) cursor: Cursor,
    pub(super) progress: Progress,
    /// Reasoning visibility by part index for the open message, carried
    /// in the cursor token so a resumed projection keeps the policy.
    pub(super) reasoning: BTreeMap<u32, norte_core::ReasoningVisibility>,
}

impl Position {
    pub(super) fn decode(token: &ObservationCursor) -> Result<Self, RuntimeError> {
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
                    let split = pair
                        .len()
                        .checked_sub(1)
                        .ok_or(RuntimeError::InvalidIdentifier)?;
                    if !pair.is_char_boundary(split) {
                        return Err(RuntimeError::InvalidIdentifier);
                    }
                    let (digits, code) = pair.split_at(split);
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

    pub(super) fn token(&self, cursor: Cursor) -> Result<ObservationCursor, RuntimeError> {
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

    pub(super) fn project(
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

    #[allow(
        clippy::match_same_arms,
        reason = "explicit current withheld events stay distinct from the fail-closed wildcard for future non-exhaustive StreamEvent variants"
    )]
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
                if !matches!(
                    self.reasoning.get(&index),
                    Some(
                        norte_core::ReasoningVisibility::Full
                            | norte_core::ReasoningVisibility::Summary
                    )
                ) =>
            {
                // Fail closed: a reasoning delta is observable only after an
                // explicit Full/Summary start was recorded for that index.
                Ok(None)
            }
            StreamEvent::Part { index, part } => {
                let Some(part) = north_domain::expose_part(&part) else {
                    return Ok(None);
                };
                self.forward(id, next, StreamEvent::Part { index, part })
            }
            other @ (StreamEvent::TextStart { .. }
            | StreamEvent::TextDelta { .. }
            | StreamEvent::ReasoningDelta { .. }
            | StreamEvent::RefusalDelta { .. }
            | StreamEvent::ToolCallStart { .. }
            | StreamEvent::ToolCallDelta { .. }
            | StreamEvent::ToolCallDone { .. }
            | StreamEvent::MediaStart { .. }
            | StreamEvent::MediaChunk { .. }
            | StreamEvent::MediaMetadata { .. }
            | StreamEvent::ProviderToolCall { .. }
            | StreamEvent::ProviderToolResult { .. }
            | StreamEvent::Citation { .. }
            | StreamEvent::Finish(_)) => self.forward(id, next, other),
            // `StreamEvent` is non-exhaustive. A future variant is withheld
            // until it receives an explicit exposure decision.
            _ => Ok(None),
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

fn message_id(id: &ExecutionId) -> Result<NorthMessageId, RuntimeError> {
    NorthMessageId::new(id.as_str()).map_err(|_| RuntimeError::InvalidIdentifier)
}

pub(super) fn lifecycle(id: &ExecutionId, phase: ExecutionLifecycle) -> Event<NorthDomain> {
    Event::Execution(ExecutionObservationPayload {
        execution_id: id.clone(),
        observation: ExecutionObservation::Lifecycle(phase),
    })
}

pub(super) fn visible(id: &ExecutionId, value: NorthMessageEvent) -> Event<NorthDomain> {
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
