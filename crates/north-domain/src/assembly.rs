//! Bounded assembly of North message observations for clients.
//!
//! Sequencing, stream identity and the byte budget belong to this
//! consumer-side projection. Folding native stream events into parts is
//! owned by the Norte SDK and is reused unchanged through
//! [`StreamAccumulator`](norte_core::StreamAccumulator) — this assembler
//! never reimplements that fold, so every native part kind (text,
//! reasoning, refusal, media, tool calls and results, provider tools,
//! extensions) assembles exactly as the SDK assembles it. Continuity
//! fragments travel on the wire as native events; merging them into
//! replay tokens needs the producing model's continuity adapter, which a
//! generic remote consumer does not hold, so assembled parts carry the
//! tokens whole parts arrived with and no others.
use crate::{NorthDomain, NorthMessageEvent, NorthMessageId};
use norte_core::{Error as SdkError, StreamAccumulator, StreamLimits};
use raep_client::{Delivery, Processed};
use raep_types::{Attachment, ExecutionId, Observed, Sequence, SessionId, StreamId};
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::num::NonZeroUsize;

/// Failure while assembling North message observations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NorthAssemblyError {
    /// The event belongs to another session or stream.
    #[error("wrong message stream")]
    Stream,
    /// A gap requires replay or rebuild before applying more output.
    #[error("message projection needs contiguous replay or rebuild")]
    Gap,
    /// The event contradicts the open-message lifecycle.
    #[error("invalid message lifecycle")]
    Lifecycle,
    /// The identity or byte bound would be exceeded.
    #[error("message assembly capacity exhausted")]
    Capacity,
}

struct Output {
    execution: ExecutionId,
    accumulator: Option<StreamAccumulator>,
    charged: usize,
}

/// Consumer-owned bounded projection for one ordered North stream.
pub struct NorthMessageAssembler {
    session: SessionId,
    stream: StreamId,
    applied: u64,
    limit: NonZeroUsize,
    remaining: usize,
    messages: BTreeMap<NorthMessageId, Output>,
}

impl NorthMessageAssembler {
    /// Starts at origin or the last applied sequence.
    pub fn new(
        attachment: &Attachment,
        after: Option<Sequence>,
        identities: NonZeroUsize,
        bytes: NonZeroUsize,
    ) -> Self {
        Self {
            session: attachment.session.clone(),
            stream: attachment.stream.clone(),
            applied: after.map_or(0, Sequence::get),
            limit: identities,
            remaining: bytes.get(),
            messages: BTreeMap::new(),
        }
    }

    /// Remaining byte budget.
    #[must_use]
    pub fn remaining_bytes(&self) -> usize {
        self.remaining
    }

    /// Applies one processed frame.
    ///
    /// # Errors
    /// Rejects stream mismatches, gaps, invalid native stream progression
    /// and exhausted bounds. Native fold failures surface as lifecycle or
    /// capacity errors without hiding the underlying progression.
    pub fn apply(
        &mut self,
        processed: &Processed<NorthDomain>,
    ) -> Result<Option<Observed<crate::Message>>, NorthAssemblyError> {
        if matches!(
            processed.delivery,
            Delivery::Gap { .. } | Delivery::ReplayExpired { .. } | Delivery::Interrupted
        ) {
            return Err(NorthAssemblyError::Gap);
        }
        let raep_types::Frame::Event(event) = &processed.frame else {
            return Ok(None);
        };
        let metadata = &event.header.metadata;
        if metadata.session != self.session || metadata.position.stream != self.stream {
            return Err(NorthAssemblyError::Stream);
        }
        let Delivery::Deliver { sequence } = processed.delivery else {
            return Ok(None);
        };
        if metadata.position.sequence.get() != sequence
            || self.applied.checked_add(1) != Some(sequence)
        {
            return Err(NorthAssemblyError::Gap);
        }
        let result = match &event.message {
            raep_types::Event::Message(observed) => self.update(observed)?,
            raep_types::Event::Execution(phase) if phase.observation.is_terminal() => {
                self.messages.retain(|_, output| {
                    if output.execution != phase.execution_id {
                        return true;
                    }
                    self.remaining = self.remaining.saturating_add(output.charged);
                    false
                });
                None
            }
            _ => None,
        };
        self.applied = sequence;
        Ok(result)
    }

    fn update(
        &mut self,
        observed: &Observed<NorthMessageEvent>,
    ) -> Result<Option<Observed<crate::Message>>, NorthAssemblyError> {
        match &observed.value {
            NorthMessageEvent::Opened(id) => {
                if self.messages.contains_key(id) {
                    return Err(NorthAssemblyError::Lifecycle);
                }
                if self.messages.len() >= self.limit.get() {
                    return Err(NorthAssemblyError::Capacity);
                }
                let limits = StreamLimits {
                    max_part_bytes: self.remaining,
                    max_total_bytes: self.remaining,
                    max_continuity_bytes: self.remaining,
                    ..StreamLimits::default()
                };
                self.messages.insert(
                    id.clone(),
                    Output {
                        execution: observed.execution.clone(),
                        accumulator: Some(StreamAccumulator::new(limits)),
                        charged: 0,
                    },
                );
                Ok(None)
            }
            NorthMessageEvent::Stream(event) => {
                // One execution produces one message stream in this domain,
                // and native stream events carry part indices but no
                // message identity; the execution is the association.
                let output = self
                    .messages
                    .values_mut()
                    .find(|output| output.execution == observed.execution)
                    .ok_or(NorthAssemblyError::Lifecycle)?;
                let mut counter = Budget(self.remaining);
                serde_json::to_writer(&mut counter, event)
                    .map_err(|_| NorthAssemblyError::Capacity)?;
                let charge = self
                    .remaining
                    .checked_sub(counter.0)
                    .ok_or(NorthAssemblyError::Capacity)?;
                let accumulator = output
                    .accumulator
                    .as_mut()
                    .ok_or(NorthAssemblyError::Lifecycle)?;
                accumulator
                    .apply(event.clone())
                    .map_err(|error| match error {
                        SdkError::LimitExceeded { .. } => NorthAssemblyError::Capacity,
                        _ => NorthAssemblyError::Lifecycle,
                    })?;
                output.charged = output.charged.saturating_add(charge);
                self.remaining = self.remaining.saturating_sub(charge);
                Ok(None)
            }
            NorthMessageEvent::Closed(id) => {
                let output = self
                    .messages
                    .remove(id)
                    .filter(|output| output.execution == observed.execution)
                    .ok_or(NorthAssemblyError::Lifecycle)?;
                self.remaining = self.remaining.saturating_add(output.charged);
                let accumulator = output.accumulator.ok_or(NorthAssemblyError::Lifecycle)?;
                let assembled = accumulator.finish().map_err(|error| match error {
                    SdkError::LimitExceeded { .. } => NorthAssemblyError::Capacity,
                    _ => NorthAssemblyError::Lifecycle,
                })?;
                Ok(Some(Observed {
                    execution: observed.execution.clone(),
                    value: crate::Message::new(crate::Role::Assistant, assembled.parts),
                }))
            }
        }
    }
}

struct Budget(usize);
impl Write for Budget {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(bytes.len())
            .ok_or(io::ErrorKind::WriteZero)?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
