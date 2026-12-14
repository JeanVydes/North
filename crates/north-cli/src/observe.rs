//! Finite, non-acknowledging text projection from origin, never a controller.
//! A visible execution must settle and every visible message must close.
use crate::{exchange, printable};
use raep_client::{Client, MessageAssembler};
use raep_net::{Endpoint, Limits, NetworkCarrier, NetworkError};
use raep_types::{
    AttachAccess, AttachMode, AttachRequest, Attachment, ContentPart, ErrorCode, Event,
    ExecutionId, ExecutionLifecycle, ExecutionObservation, ExecutionOutcome, Frame, InvocationId,
    Message, MessageEvent, MessageId, Observed, Request, Response, Sequence, SessionId,
    SessionTarget, StandardErrorCode, StreamId,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroUsize,
};

const MAX_EVENTS: u64 = 1024;
const TEXT_BYTES: usize = 1024 * 1024;
const IDENTITIES: usize = 64;

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("observer endpoint unavailable or authentication denied")]
    Endpoint(#[from] NetworkError),
    #[error(transparent)]
    Exchange(#[from] exchange::Error<NetworkError>),
    #[error("unexpected observer binding or stream")]
    Binding,
    #[error("observation exceeds the bounded projection")]
    Limit,
    #[error("incomplete observation at the retained boundary")]
    Incomplete,
    #[error("invalid execution or message lifecycle")]
    Lifecycle,
    #[error("unsupported observation; expected text and execution lifecycle only")]
    Unsupported,
    #[error("inconsistent or oversized message projection")]
    Assembly(#[from] raep_client::AssemblyError),
    #[error("invalid observation cursor")]
    Cursor(#[from] raep_client::ClientError),
}

#[derive(Serialize)]
pub(super) struct Report {
    session: SessionId,
    stream: StreamId,
    high_water: Option<Sequence>,
    entries: Vec<Entry>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Entry {
    Withheld {
        sequence: Sequence,
    },
    Message {
        sequence: Sequence,
        execution: ExecutionId,
        message: MessageId,
        parts: Vec<String>,
    },
    Settled {
        sequence: Sequence,
        execution: ExecutionId,
        outcome: Outcome,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Completed,
    Indeterminate,
    Failed,
    Cancelled,
}

pub(super) async fn fetch(endpoint: Endpoint, session: SessionId) -> Result<Report, Error> {
    let endpoint = endpoint.with_limits(Limits {
        frame_bytes: printable::LIMIT,
        ..Limits::default()
    })?;
    let mut client = exchange::connect(endpoint.websocket().await?).await?;
    let result = observe(&mut client, session).await;
    // Retire this physical connection, not the session. Never ACK this snapshot.
    let closed = client.shutdown().await;
    let report = result?;
    closed.map_err(exchange::Error::Shutdown)?;
    Ok(report)
}

async fn attach(
    client: &mut Client<NetworkCarrier>,
    session: &SessionId,
) -> Result<Attachment, Error> {
    let request = Request::Attach(AttachRequest {
        target: SessionTarget::Existing(session.clone()),
        access: AttachAccess::Observe,
        invocation: InvocationId::generate(),
        after: None,
    });
    let id = exchange::send(client, request).await?;
    let Response::Attached(binding) =
        exchange::reply::<NetworkError>(exchange::next(client).await?, &id)?
    else {
        return Err(Error::Binding);
    };
    if &binding.session != session
        || binding.mode != AttachMode::Observer
        || client.attachment() != Some(&binding)
        || client.cursor().is_some()
    {
        return Err(Error::Binding);
    }
    Ok(binding)
}

async fn observe(client: &mut Client<NetworkCarrier>, session: SessionId) -> Result<Report, Error> {
    let binding = attach(client, &session).await?;
    let count = binding.high_water.map_or(0, Sequence::get);
    if count > MAX_EVENTS {
        return Err(Error::Limit);
    }
    let mut projection = Projection::default();
    let mut assembler = MessageAssembler::new(
        &binding,
        None,
        NonZeroUsize::new(IDENTITIES).ok_or(Error::Limit)?,
        NonZeroUsize::new(TEXT_BYTES).ok_or(Error::Limit)?,
    );
    // H bounds work, never seeds delivery state. RAEP verifies each position.
    for _ in 0..count {
        let item = exchange::next(client).await?;
        let Frame::Event(frame) = &item.frame else {
            return Err(Error::Binding);
        };
        let message = assembler.apply(&item)?;
        projection.apply(
            frame.header.metadata.position.sequence,
            &frame.message,
            message,
        )?;
        client.confirm_processed(&item)?;
    }
    match (binding.high_water, client.cursor()) {
        (None, None) => {}
        (Some(end), Some(cursor)) if cursor.stream == binding.stream && cursor.sequence == end => {}
        _ => return Err(Error::Binding),
    }
    Ok(Report {
        session,
        stream: binding.stream,
        high_water: binding.high_water,
        entries: projection.finish()?,
    })
}

#[derive(Default)]
struct Projection {
    entries: Vec<Entry>,
    active: BTreeMap<ExecutionId, ExecutionLifecycle>,
    settled: BTreeSet<ExecutionId>,
    // Assembly discards unclosed parts on settlement; a complete read must not.
    open: BTreeSet<(ExecutionId, MessageId)>,
    text_bytes: usize,
}

impl Projection {
    fn apply(
        &mut self,
        sequence: Sequence,
        event: &Event,
        assembled: Option<Observed<Message>>,
    ) -> Result<(), Error> {
        match event {
            Event::Withheld(_) => self.entries.push(Entry::Withheld { sequence }),
            Event::Execution(payload) => {
                let ExecutionObservation::Lifecycle(phase) = &payload.observation else {
                    return Err(Error::Unsupported);
                };
                self.lifecycle(sequence, &payload.execution_id, phase)?;
            }
            Event::Message(item) => {
                if !self.active.contains_key(&item.execution) {
                    return Err(Error::Lifecycle);
                }
                match &item.value {
                    MessageEvent::Opened(id) => {
                        self.open.insert((item.execution.clone(), id.clone()));
                    }
                    MessageEvent::Closed(id) => {
                        if !self.open.remove(&(item.execution.clone(), id.clone())) {
                            return Err(Error::Lifecycle);
                        }
                        self.message(sequence, assembled.ok_or(Error::Incomplete)?)?;
                    }
                    MessageEvent::PartAdded(part) if !matches!(part.part, ContentPart::Text(_)) => {
                        return Err(Error::Unsupported);
                    }
                    MessageEvent::PartAdded(_) | MessageEvent::PartDelta(_) => {}
                }
            }
            _ => return Err(Error::Unsupported),
        }
        Ok(())
    }

    fn lifecycle(
        &mut self,
        sequence: Sequence,
        id: &ExecutionId,
        phase: &ExecutionLifecycle,
    ) -> Result<(), Error> {
        let valid = match self.active.get(id) {
            Some(previous) => previous.can_transition_to(phase),
            None => matches!(phase, ExecutionLifecycle::Admitted) && !self.settled.contains(id),
        };
        if !valid {
            return Err(Error::Lifecycle);
        }
        if let Some(outcome) = phase.outcome() {
            if self.open.iter().any(|(execution, _)| execution == id) {
                return Err(Error::Incomplete);
            }
            self.active.remove(id);
            self.settled.insert(id.clone());
            self.entries.push(Entry::Settled {
                sequence,
                execution: id.clone(),
                outcome: match outcome {
                    ExecutionOutcome::Completed { .. } => Outcome::Completed,
                    ExecutionOutcome::Failed {
                        code: ErrorCode::Standard(StandardErrorCode::Indeterminate),
                        ..
                    } => Outcome::Indeterminate,
                    ExecutionOutcome::Failed { .. } => Outcome::Failed,
                    ExecutionOutcome::Cancelled => Outcome::Cancelled,
                },
            });
        } else {
            self.active.insert(id.clone(), phase.clone());
        }
        Ok(())
    }

    fn message(&mut self, sequence: Sequence, message: Observed<Message>) -> Result<(), Error> {
        let mut parts = Vec::new();
        for part in message.value.content.into_inner() {
            let ContentPart::Text(text) = part else {
                return Err(Error::Unsupported);
            };
            self.text_bytes = self
                .text_bytes
                .checked_add(text.len())
                .filter(|bytes| *bytes <= TEXT_BYTES)
                .ok_or(Error::Limit)?;
            parts.push(text);
        }
        self.entries.push(Entry::Message {
            sequence,
            execution: message.execution,
            message: message.value.id,
            parts,
        });
        Ok(())
    }

    fn finish(self) -> Result<Vec<Entry>, Error> {
        if self.open.is_empty() && self.active.is_empty() {
            Ok(self.entries)
        } else {
            Err(Error::Incomplete)
        }
    }
}

#[cfg(test)]
mod tests;
