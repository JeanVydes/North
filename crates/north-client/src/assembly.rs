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
    Observed, Role, SessionId, StreamAccumulator, StreamId, StreamLimits, Usage,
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
    remaining_bytes: usize,
    messages: BTreeMap<NorthMessageId, OpenOutput>,
    usages: BTreeMap<ExecutionId, Usage>,
}

impl MessageAssembler {
    /// Creates an origin-bound assembler starting at sequence 0.
    ///
    /// Resuming mid-message without the prior accumulator state cannot fold
    /// incremental events coherently; rebuild from stream origin or an
    /// authoritative snapshot instead.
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
            remaining_bytes: max_bytes.get(),
            messages: BTreeMap::new(),
            usages: BTreeMap::new(),
        }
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
    /// and exhausted identity or byte bounds.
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
                output
                    .accumulator
                    .apply(event.clone())
                    .map_err(|err| match err {
                        norte_core::Error::LimitExceeded { .. } => AssemblyError::Capacity,
                        _ => AssemblyError::Lifecycle,
                    })?;
                output.charged = output.charged.saturating_add(charge);
                self.remaining_bytes = self.remaining_bytes.saturating_sub(charge);
                Ok(None)
            }
            NorthMessageEvent::Closed(id) => {
                let owns = self
                    .messages
                    .get(id)
                    .is_some_and(|out| out.execution == observed.execution);
                if !owns {
                    return Err(AssemblyError::Lifecycle);
                }
                let output = self.messages.remove(id).ok_or(AssemblyError::Lifecycle)?;
                self.remaining_bytes = self.remaining_bytes.saturating_add(output.charged);
                let finished = output.accumulator.finish().map_err(|err| match err {
                    norte_core::Error::LimitExceeded { .. } => AssemblyError::Capacity,
                    _ => AssemblyError::Lifecycle,
                })?;
                let usage = self
                    .usages
                    .remove(&output.execution)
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
