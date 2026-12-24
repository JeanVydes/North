//! Bounded assembly of North message observations for this client.
//!
//! Sequencing, stream identity and the cumulative traffic budget belong
//! to this consumer-side projection. Folding native stream events into
//! parts is owned by the Norte SDK and is reused unchanged through
//! [`StreamAccumulator`](norte_core::StreamAccumulator) — this assembler
//! never reimplements that fold, so every native part kind assembles
//! exactly as the SDK assembles it. Retained-memory bounds are the
//! accumulator's own [`StreamLimits`](norte_core::StreamLimits) defaults
//! (the SDK's canonical policy); the assembler's byte budget is a
//! separate, cumulative bound on serialized stream traffic consumed
//! over the assembler's lifetime, refunded per closed message only in
//! the accounting sense documented on the type. The two bounds limit
//! different resources and neither substitutes for the other.
//!
//! Continuity fragments are withheld by the host's exposure policy, so
//! assembled parts carry whatever tokens whole parts arrived with and
//! no others. The assembler is origin-bound: it consumes one ordered
//! stream from its first sequence. Resuming mid-stream without the
//! accumulator state would lose the open message, so callers rebuild
//! by replaying from the origin (within the retained window) instead
//! of restoring a bare sequence cursor.
use norte_core::{Error as SdkError, StreamAccumulator};
use north_domain::{
    FinishReason, Message, NorthDomain, NorthMessageEvent, NorthMessageId, Role, Usage,
};
use raep_client::{Delivery, Processed};
use raep_types::{Attachment, Event, ExecutionId, Observed, SessionId, StreamId};
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::num::NonZeroUsize;

/// Failure while assembling North message observations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum NorthAssemblyError {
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

/// One assembled message with the native outcome metadata the fold and
/// the usage events produced. `finish_reason` is `None` exactly when
/// the stream closed without a native finish event (a partial message
/// from a failed or cancelled execution); `usage` is the last usage
/// reported for the execution, or the accumulator's default when the
/// provider never reported any. The message origin (model, generation)
/// is host-side provenance the remote stream does not carry and is
/// never fabricated here.
#[allow(
    dead_code,
    reason = "the prompt consumer uses assembler presence as its validity oracle; complete metadata is the assembler's public result for tests and future consumers"
)]
pub(crate) struct AssembledMessage {
    /// The assembled native message.
    pub(crate) message: Message,
    /// Why the provider stopped, when it finished the stream natively.
    pub(crate) finish_reason: Option<FinishReason>,
    /// Last usage reported for the execution.
    pub(crate) usage: Usage,
}

struct Output {
    execution: ExecutionId,
    accumulator: Option<StreamAccumulator>,
    charged: usize,
}

/// Consumer-owned bounded projection for one ordered North stream.
pub(super) struct NorthMessageAssembler {
    session: SessionId,
    stream: StreamId,
    applied: u64,
    limit: NonZeroUsize,
    remaining: usize,
    messages: BTreeMap<NorthMessageId, Output>,
    usages: BTreeMap<ExecutionId, Usage>,
}

impl NorthMessageAssembler {
    /// Starts at the stream origin. There is deliberately no
    /// sequence-cursor parameter: restarting mid-message without the
    /// open accumulator would misapply the next incremental event.
    pub(super) fn new(
        attachment: &Attachment,
        identities: NonZeroUsize,
        bytes: NonZeroUsize,
    ) -> Self {
        Self {
            session: attachment.session.clone(),
            stream: attachment.stream.clone(),
            applied: 0,
            limit: identities,
            remaining: bytes.get(),
            messages: BTreeMap::new(),
            usages: BTreeMap::new(),
        }
    }

    /// Applies one processed frame.
    ///
    /// # Errors
    /// Rejects stream mismatches, gaps, invalid native stream progression
    /// and exhausted bounds. Native fold failures surface as lifecycle or
    /// capacity errors without hiding the underlying progression.
    pub(super) fn apply(
        &mut self,
        processed: &Processed<NorthDomain>,
    ) -> Result<Option<Observed<AssembledMessage>>, NorthAssemblyError> {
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
            Event::Message(observed) => self.update(observed)?,
            Event::Usage(observed) => {
                self.usages
                    .insert(observed.execution.clone(), observed.value.clone());
                None
            }
            Event::Execution(phase) if phase.observation.is_terminal() => {
                self.messages.retain(|_, output| {
                    if output.execution != phase.execution_id {
                        return true;
                    }
                    self.remaining = self.remaining.saturating_add(output.charged);
                    false
                });
                self.usages.remove(&phase.execution_id);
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
    ) -> Result<Option<Observed<AssembledMessage>>, NorthAssemblyError> {
        match &observed.value {
            NorthMessageEvent::Opened(id) => {
                if self.messages.contains_key(id)
                    || self
                        .messages
                        .values()
                        .any(|output| output.execution == observed.execution)
                {
                    // One open message per execution: native stream
                    // events carry no message identity, so a second
                    // open for the same execution would be ambiguous.
                    return Err(NorthAssemblyError::Lifecycle);
                }
                if self.messages.len() >= self.limit.get() {
                    return Err(NorthAssemblyError::Capacity);
                }
                self.messages.insert(
                    id.clone(),
                    Output {
                        execution: observed.execution.clone(),
                        accumulator: Some(StreamAccumulator::new(
                            norte_core::StreamLimits::default(),
                        )),
                        charged: 0,
                    },
                );
                Ok(None)
            }
            NorthMessageEvent::Stream(event) => {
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
                // Validate ownership before removing anything: a
                // rejected close must not destroy another message's
                // accumulator or its accounting.
                let execution = self
                    .messages
                    .get(id)
                    .filter(|output| output.execution == observed.execution)
                    .ok_or(NorthAssemblyError::Lifecycle)?
                    .execution
                    .clone();
                let output = self
                    .messages
                    .remove(id)
                    .ok_or(NorthAssemblyError::Lifecycle)?;
                self.remaining = self.remaining.saturating_add(output.charged);
                let accumulator = output.accumulator.ok_or(NorthAssemblyError::Lifecycle)?;
                let assembled = accumulator.finish().map_err(|error| match error {
                    SdkError::LimitExceeded { .. } => NorthAssemblyError::Capacity,
                    _ => NorthAssemblyError::Lifecycle,
                })?;
                let usage = self.usages.remove(&execution).unwrap_or(assembled.usage);
                Ok(Some(Observed {
                    execution: observed.execution.clone(),
                    value: AssembledMessage {
                        message: Message::new(Role::Assistant, assembled.parts),
                        finish_reason: assembled.finish_reason,
                        usage,
                    },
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

#[cfg(test)]
#[path = "../../tests/private/assembly.rs"]
mod tests;
