//! Presentation-agnostic bounded assembly of North message observations.
//!
//! Reuses [`StreamAccumulator`](norte_core::StreamAccumulator) verbatim for
//! native stream-event folding and [`north_domain::encoded_len_limited`] for
//! cumulative traffic accounting. Continuity fragments withheld by host policy
//! are never fabricated.

use crate::delivery::EventDelivery;
use crate::errors::AssemblyError;
use north_domain::{
    Attachment, Event, ExecutionId, FinishReason, Message, NorthMessageEvent, NorthMessageId,
    Observed, Role, SessionId, StreamAccumulator, StreamId, StreamLimits, StreamPosition, Usage,
    encoded_len_limited,
};
use std::collections::BTreeMap;
use std::num::NonZeroUsize;

/// One completely assembled North message with native outcome metadata.
#[derive(Clone, Debug, PartialEq)]
pub struct AssembledMessage {
    /// Assembled native message preserving every part kind verbatim.
    pub message: Message,
    /// Native provider finish reason when the stream completed normally.
    pub finish_reason: Option<FinishReason>,
    /// Last usage reported for the execution, or the accumulator default.
    pub usage: Usage,
}

struct OpenOutput {
    execution: ExecutionId,
    accumulator: StreamAccumulator,
    charged: usize,
}

/// Bounded consumer-side assembler for one ordered North session stream.
pub struct MessageAssembler {
    session: SessionId,
    stream: StreamId,
    applied: u64,
    max_open_messages: NonZeroUsize,
    max_usages: NonZeroUsize,
    remaining_bytes: usize,
    messages: BTreeMap<NorthMessageId, OpenOutput>,
    usages: BTreeMap<ExecutionId, Usage>,
}

impl MessageAssembler {
    /// Creates an origin-bound assembler starting at sequence 0.
    ///
    /// Resuming mid-message without the prior accumulator state cannot fold
    /// incremental events coherently; rebuild from stream origin or an
    /// authoritative snapshot using [`Self::from_snapshot_position`] instead.
    #[must_use]
    pub fn new(
        attachment: &Attachment,
        max_open_messages: NonZeroUsize,
        max_bytes: NonZeroUsize,
    ) -> Self {
        Self {
            session: attachment.session.clone(),
            stream: attachment.stream.clone(),
            applied: 0,
            max_open_messages,
            max_usages: max_open_messages,
            remaining_bytes: max_bytes.get(),
            messages: BTreeMap::new(),
            usages: BTreeMap::new(),
        }
    }

    /// Creates an assembler initialized at an authoritative snapshot cursor.
    ///
    /// The caller must supply a `position` lying on a clean message boundary:
    /// subsequent events must strictly follow `position.sequence + 1`, and any
    /// orphaned mid-message `Stream` or `Closed` event is rejected with
    /// [`AssemblyError::Lifecycle`].
    ///
    /// # Errors
    /// Returns [`AssemblyError::Stream`] if `position.stream` does not match
    /// `attachment.stream`.
    pub fn from_snapshot_position(
        attachment: &Attachment,
        position: &StreamPosition,
        max_open_messages: NonZeroUsize,
        max_bytes: NonZeroUsize,
    ) -> Result<Self, AssemblyError> {
        if position.stream != attachment.stream {
            return Err(AssemblyError::Stream);
        }
        Ok(Self {
            session: attachment.session.clone(),
            stream: attachment.stream.clone(),
            applied: position.sequence.get(),
            max_open_messages,
            max_usages: max_open_messages,
            remaining_bytes: max_bytes.get(),
            messages: BTreeMap::new(),
            usages: BTreeMap::new(),
        })
    }

    /// Overrides the maximum number of distinct executions whose pending
    /// [`Usage`] may be retained simultaneously. Defaults to
    /// `max_open_messages`.
    #[must_use]
    pub const fn with_max_usages(mut self, max_usages: NonZeroUsize) -> Self {
        self.max_usages = max_usages;
        self
    }

    /// Last contiguous stream sequence folded by this assembler.
    #[must_use]
    pub fn applied_sequence(&self) -> u64 {
        self.applied
    }

    /// Number of currently open messages held in memory.
    #[must_use]
    pub fn open_messages(&self) -> usize {
        self.messages.len()
    }

    /// Number of distinct executions currently holding a pending [`Usage`].
    #[must_use]
    pub fn tracked_usages(&self) -> usize {
        self.usages.len()
    }

    /// Remaining cumulative byte budget across all open messages.
    #[must_use]
    pub fn remaining_bytes(&self) -> usize {
        self.remaining_bytes
    }

    /// Applies one sequenced [`EventDelivery`] in strict contiguous order.
    ///
    /// Returns `Some(observed_message)` when a message closes cleanly.
    ///
    /// # Errors
    /// Rejects stream mismatches, gaps, invalid native stream progression,
    /// and exhausted identity, usage, or byte bounds. On error, assembler
    /// state and `applied_sequence` remain unchanged.
    pub fn apply(
        &mut self,
        delivery: &EventDelivery,
    ) -> Result<Option<Observed<AssembledMessage>>, AssemblyError> {
        let metadata = &delivery.envelope.header.metadata;
        if metadata.session != self.session || metadata.position.stream != self.stream {
            return Err(AssemblyError::Stream);
        }
        let sequence = metadata.position.sequence.get();
        if self.applied.checked_add(1) != Some(sequence) {
            return Err(AssemblyError::Gap);
        }
        let assembled = match &delivery.envelope.message {
            Event::Message(observed) => self.apply_message(observed)?,
            Event::Usage(observed) => {
                if !self.usages.contains_key(&observed.execution)
                    && self.usages.len() >= self.max_usages.get()
                {
                    return Err(AssemblyError::Capacity);
                }
                self.usages
                    .insert(observed.execution.clone(), observed.value.clone());
                None
            }
            Event::Execution(payload) if payload.observation.is_terminal() => {
                self.drop_execution(&payload.execution_id);
                None
            }
            _ => None,
        };
        self.applied = sequence;
        Ok(assembled)
    }

    fn drop_execution(&mut self, execution: &ExecutionId) {
        self.messages.retain(|_, output| {
            if &output.execution != execution {
                return true;
            }
            self.remaining_bytes = self.remaining_bytes.saturating_add(output.charged);
            false
        });
        self.usages.remove(execution);
    }

    fn apply_message(
        &mut self,
        observed: &Observed<NorthMessageEvent>,
    ) -> Result<Option<Observed<AssembledMessage>>, AssemblyError> {
        match &observed.value {
            NorthMessageEvent::Opened(id) => {
                if self.messages.contains_key(id)
                    || self
                        .messages
                        .values()
                        .any(|out| out.execution == observed.execution)
                {
                    return Err(AssemblyError::Lifecycle);
                }
                if self.messages.len() >= self.max_open_messages.get() {
                    return Err(AssemblyError::Capacity);
                }
                self.messages.insert(
                    id.clone(),
                    OpenOutput {
                        execution: observed.execution.clone(),
                        accumulator: StreamAccumulator::new(StreamLimits::default()),
                        charged: 0,
                    },
                );
                Ok(None)
            }
            NorthMessageEvent::Stream(event) => {
                let output = self
                    .messages
                    .values_mut()
                    .find(|out| out.execution == observed.execution)
                    .ok_or(AssemblyError::Lifecycle)?;
                let charge = encoded_len_limited(event, self.remaining_bytes)
                    .map_err(|_| AssemblyError::Capacity)?;
                // Stage `ToolCallDone` on a clone because the pinned SDK version
                // removes the partial before validating tool name and JSON arguments.
                if matches!(event, north_domain::StreamEvent::ToolCallDone { .. }) {
                    let mut staged = output.accumulator.clone();
                    staged
                        .apply(event.clone())
                        .map_err(|err| map_stream_error(&err))?;
                    output.accumulator = staged;
                } else {
                    output
                        .accumulator
                        .apply(event.clone())
                        .map_err(|err| map_stream_error(&err))?;
                }
                output.charged = output.charged.saturating_add(charge);
                self.remaining_bytes = self.remaining_bytes.saturating_sub(charge);
                Ok(None)
            }
            NorthMessageEvent::Closed(id) => {
                // Validate on a clone before removing the open entry so a
                // failing `finish()` leaves the assembler completely intact.
                let finished = self
                    .messages
                    .get(id)
                    .filter(|out| out.execution == observed.execution)
                    .ok_or(AssemblyError::Lifecycle)?
                    .accumulator
                    .clone()
                    .finish()
                    .map_err(|err| map_stream_error(&err))?;
                let removed = self.messages.remove(id).ok_or(AssemblyError::Lifecycle)?;
                self.remaining_bytes = self.remaining_bytes.saturating_add(removed.charged);
                let usage = self
                    .usages
                    .remove(&removed.execution)
                    .unwrap_or(finished.usage);
                Ok(Some(Observed {
                    execution: observed.execution.clone(),
                    value: AssembledMessage {
                        message: Message::new(Role::Assistant, finished.parts),
                        finish_reason: finished.finish_reason,
                        usage,
                    },
                }))
            }
        }
    }
}

fn map_stream_error(error: &norte_core::Error) -> AssemblyError {
    match error {
        norte_core::Error::LimitExceeded { .. } => AssemblyError::Capacity,
        _ => AssemblyError::Lifecycle,
    }
}
