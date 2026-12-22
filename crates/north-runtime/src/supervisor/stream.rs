//! Bounded live event forwarding and partial recovery for supervised streams.

use super::execution::record;
use super::failure::{GenerationFailure, GenerationOutcome, StreamOutcome};
use super::inference::Link;
use super::{BoundModel, Shared, Supervised, SupervisionError, Supervisor};
use crate::{Admission, ExecutionId, Outcome, Owner, Store, Submission};
use futures_util::StreamExt;
use norte_core::{
    Accumulated, FinishReason, Model, ModelRequest, ModelStream, StreamAccumulator, StreamEvent,
    StreamLimits, Usage,
};
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, timeout_at};
use tokio_util::sync::CancellationToken;

const MAX_EVENTS: usize = 16_384;

/// Maximum live stream event buffer capacity permitted by the supervisor.
const MAX_STREAM_BUFFER: usize = 1024;

/// Bounded, non-blocking live event forwarder attached to one generation.
#[derive(Clone)]
pub(super) struct EventSink {
    sender: mpsc::Sender<StreamEvent>,
    dropped: Arc<AtomicBool>,
    revoked: CancellationToken,
}

impl EventSink {
    pub(super) fn emit(&self, event: StreamEvent) {
        if self.revoked.is_cancelled() {
            return;
        }
        if self.sender.try_send(event).is_err() {
            self.dropped.store(true, Ordering::Relaxed);
        }
    }
}

pub(super) enum OutcomeSink {
    Settled(oneshot::Sender<GenerationOutcome>),
    Stream(oneshot::Sender<StreamOutcome>),
}

impl OutcomeSink {
    pub(super) fn send(self, outcome: GenerationOutcome, partial: Option<Accumulated>) {
        match self {
            Self::Settled(sender) => {
                let _ = sender.send(outcome);
            }
            Self::Stream(sender) => {
                let _ = sender.send(StreamOutcome {
                    result: outcome,
                    partial,
                });
            }
        }
    }
}

/// Live handles returned by [`generate_supervised_stream`].
pub struct SupervisedStream {
    /// Host execution identity.
    pub execution: ExecutionId,
    /// Bounded live native SDK stream events.
    pub events: mpsc::Receiver<StreamEvent>,
    /// Set to `true` if a slow observer caused live events to be dropped.
    pub dropped_events: Arc<AtomicBool>,
    /// Terminal settled outcome and recovered partial output after capacity release.
    pub outcome: oneshot::Receiver<StreamOutcome>,
}

/// Recovers valid completed parts and observed usage from an interrupted fold.
pub(super) fn recover_partial(fold: StreamAccumulator, out: &mut Option<Accumulated>) {
    let (recovered, _) = fold.recover();
    if !recovered.parts.is_empty() || recovered.usage != Usage::default() {
        *out = Some(recovered);
    }
}

/// Trusted-host supervised generation with bounded live streaming and partial
/// usage recovery.
///
/// # Errors
/// Reports invalid buffer bounds, incompatible bindings, invalid limits,
/// authorization failures and capacity exhaustion.
#[allow(
    clippy::too_many_arguments,
    reason = "mirrors generate_supervised with one explicit bounded buffer capacity"
)]
pub async fn generate_supervised_stream<S: Store + Send + Sync + 'static>(
    supervisor: &Supervisor<S>,
    owner: &Owner,
    request: Submission,
    binding: BoundModel,
    generation: ModelRequest,
    stop: CancellationToken,
    revoked: CancellationToken,
    event_buffer: NonZeroUsize,
) -> Supervised<SupervisedStream, S::Error> {
    if event_buffer.get() > MAX_STREAM_BUFFER {
        return Err(SupervisionError::Limits);
    }
    let (event_tx, events) = mpsc::channel(event_buffer.get());
    let dropped_events = Arc::new(AtomicBool::new(false));
    let (output, outcome) = oneshot::channel();
    let link = Link {
        stop,
        revoked: revoked.clone(),
        events: Some(EventSink {
            sender: event_tx,
            dropped: Arc::clone(&dropped_events),
            revoked,
        }),
        output: OutcomeSink::Stream(output),
    };
    let admission = supervisor
        .generate(owner, request, binding, generation, Some(link), None)
        .await?;
    let execution = match admission {
        Admission::Fresh(id) | Admission::Replay(id) => id,
    };
    Ok(SupervisedStream {
        execution,
        events,
        dropped_events,
        outcome,
    })
}

pub(super) fn stream_within_bounds(requested: StreamLimits) -> bool {
    let ceiling = StreamLimits::default();
    requested.max_part_bytes <= ceiling.max_part_bytes
        && requested.max_total_bytes <= ceiling.max_total_bytes
        && requested.max_parts <= ceiling.max_parts
        && requested.max_continuity_bytes <= ceiling.max_continuity_bytes
}

pub(super) fn cancelled_or_unknown(cancelled: bool) -> GenerationFailure {
    if cancelled {
        GenerationFailure::Cancelled
    } else {
        GenerationFailure::Unknown
    }
}

pub(super) fn translate<T, E>(
    result: Result<norte_core::Result<T>, tokio::time::error::Elapsed>,
) -> Supervised<T, E> {
    result
        .map_err(|_| SupervisionError::IncompleteInference)?
        .map_err(SupervisionError::Inference)
}

#[allow(
    clippy::too_many_arguments,
    reason = "stream loop processes events against fold, deadline, stop signal, and sink"
)]
pub(super) async fn drive_stream<S: Store + Send + Sync + 'static>(
    shared: &Arc<Shared<S>>,
    model: &dyn Model,
    owner: &Owner,
    id: &ExecutionId,
    stream: &mut ModelStream,
    fold: &mut StreamAccumulator,
    deadline: Instant,
    stop: &CancellationToken,
    events: Option<&EventSink>,
) -> Supervised<(Outcome, Option<Accumulated>), S::Error> {
    let mut finished = false;
    for received in 0..=MAX_EVENTS {
        let event = tokio::select! {
            biased;
            () = stop.cancelled() => return Ok((Outcome::Indeterminate, None)),
            result = timeout_at(deadline, stream.next()) => result
                .map_err(|_| SupervisionError::IncompleteInference)?,
        };
        let Some(event) = event else {
            if !finished {
                return Err(SupervisionError::IncompleteInference);
            }
            let done = std::mem::replace(fold, StreamAccumulator::new(StreamLimits::default()))
                .finish()
                .map_err(SupervisionError::Inference)?;
            return match done.finish_reason {
                Some(FinishReason::Cancelled) => Ok((Outcome::Cancelled, Some(done))),
                Some(_) => Ok((Outcome::Completed, Some(done))),
                None => Err(SupervisionError::IncompleteInference),
            };
        };
        if received == MAX_EVENTS {
            return Err(SupervisionError::IncompleteInference);
        }
        let event = event.map_err(SupervisionError::Inference)?;
        accept(fold, model, &event, &mut finished)?;
        if let Some(sink) = events {
            sink.emit(event.clone());
        }
        record(shared, owner, id, event).await?;
    }
    Err(SupervisionError::IncompleteInference)
}

fn accept<E>(
    fold: &mut StreamAccumulator,
    model: &dyn Model,
    event: &StreamEvent,
    finished: &mut bool,
) -> Supervised<(), E> {
    if matches!(event, StreamEvent::Finish(_)) {
        if *finished {
            return Err(SupervisionError::IncompleteInference);
        }
        *finished = true;
    }
    match event.clone() {
        StreamEvent::Continuity { index, fragment } => {
            fold.merge_continuity(index, fragment, model.continuity())
                .map_err(SupervisionError::Inference)?;
        }
        native => {
            fold.apply(native).map_err(SupervisionError::Inference)?;
        }
    }
    Ok(())
}
