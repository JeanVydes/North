//! Reserve one attempt, run its authorized body and commit the outcome.

use crate::{Change, ExecutionId, Outcome, Owner, Snapshot, State, Store, StoreError};
use futures_util::StreamExt;
use norte_core::{Accumulated, FinishReason, Model, ModelRequest, StreamAccumulator, StreamEvent};
use std::{sync::Arc, time::Duration};
use tokio::time::{Instant, timeout_at};
use tokio_util::sync::CancellationToken;

use super::{Shared, Supervised, SupervisionError, Work, behavior::Terminal, store_error};

const MAX_EVENTS: usize = 16_384;
const MAX_GENERATION_TIME: Duration = Duration::from_secs(120);

pub(super) async fn run<S: Store + Send + Sync + 'static>(
    shared: &Arc<Shared<S>>,
    owner: &Owner,
    id: &ExecutionId,
    work: Work,
    stop: &CancellationToken,
) -> Supervised<Option<Accumulated>, S::Error> {
    if !begin(shared, owner, id, stop).await? {
        return Ok(None);
    }
    if stop.is_cancelled() {
        // Neither the model nor an external behavior has been invoked.
        settle(shared, owner, id, Outcome::Cancelled).await?;
        return Ok(None);
    }
    let completion = match work {
        Work::Generation(binding, request, _) => {
            generation(shared, binding.port.as_ref(), owner, id, *request, stop)
                .await
                .map(|(outcome, output)| (Terminal::Outcome(outcome), None, output))
        }
        Work::Behavior(body) => {
            let (change, deliver) = super::behavior::execute(body, id.clone(), stop).await;
            Ok((change, deliver, None))
        }
    };
    match completion {
        Ok((terminal, deliver, output)) => {
            let committed =
                match change(shared, owner, id, move |prior| terminal.change(prior)).await {
                    Ok(committed) => committed,
                    Err(MutationError::ResultCapacity) => {
                        // The payload CAS definitely did not commit; the external effect
                        // may have run. Settle without a result or another attempt.
                        settle(shared, owner, id, Outcome::Indeterminate).await?;
                        return Ok(None);
                    }
                    Err(error) => return Err(error.into_runtime()),
                };
            if committed.state() == State::Terminal(Outcome::Completed)
                && let Some(send) = deliver
            {
                send();
            }
            Ok(output)
        }
        Err(error) => {
            // Do not claim a known provider rejection or success on a codec,
            // transport, timeout or observation failure after Start.
            settle(shared, owner, id, Outcome::Indeterminate).await?;
            Err(error)
        }
    }
}

async fn generation<S: Store + Send + Sync + 'static>(
    shared: &Arc<Shared<S>>,
    model: &dyn Model,
    owner: &Owner,
    id: &ExecutionId,
    request: ModelRequest,
    stop: &CancellationToken,
) -> Supervised<(Outcome, Option<Accumulated>), S::Error> {
    if model.reference() != &request.model {
        return Ok((Outcome::Failed, None));
    }
    let deadline = Instant::now()
        .checked_add(MAX_GENERATION_TIME)
        .ok_or(SupervisionError::IncompleteInference)?;
    let mut fold = StreamAccumulator::new(request.limits);
    // Opening a stream can send a request before the future resolves.
    // Cancellation after entering this race cannot prove no dispatch.
    let mut stream = tokio::select! {
        biased;
        () = stop.cancelled() => return Ok((Outcome::Indeterminate, None)),
        result = timeout_at(deadline, model.stream(request)) => translate(result)?,
    };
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
            let result = fold.finish().map_err(SupervisionError::Inference)?;
            return match result.finish_reason {
                Some(FinishReason::Cancelled) => Ok((Outcome::Cancelled, None)),
                Some(_) => Ok((Outcome::Completed, Some(result))),
                None => Err(SupervisionError::IncompleteInference),
            };
        };
        if received == MAX_EVENTS {
            return Err(SupervisionError::IncompleteInference);
        }
        let event = event.map_err(SupervisionError::Inference)?;
        accept(&mut fold, model, &event, &mut finished)?;
        // FinishReason belongs to the SDK event. Tool calls, truncation and
        // refusals do not imply a failed supervisor or schedule another attempt.
        record(shared, owner, id, event).await?;
    }
    Err(SupervisionError::IncompleteInference)
}

fn translate<T, E>(
    result: Result<norte_core::Result<T>, tokio::time::error::Elapsed>,
) -> Supervised<T, E> {
    result
        .map_err(|_| SupervisionError::IncompleteInference)?
        .map_err(SupervisionError::Inference)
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

pub(super) async fn begin<S: Store + Send + Sync + 'static>(
    shared: &Arc<Shared<S>>,
    owner: &Owner,
    id: &ExecutionId,
    stop: &CancellationToken,
) -> Supervised<bool, S::Error> {
    let permit = claim_start(&shared.store, owner, id, stop)
        .await
        .map_err(store_error);
    shared.changed.notify_waiters();
    match permit {
        Err(SupervisionError::Conflict) => Ok(false),
        result => result,
    }
}

async fn claim_start<S: Store>(
    store: &S,
    owner: &Owner,
    id: &ExecutionId,
    stop: &CancellationToken,
) -> Result<bool, StoreError<S::Error>> {
    let current = store.snapshot(owner, id).await?;
    if current.state() != State::Admitted {
        return Ok(false);
    }
    let cancelled = stop.is_cancelled();
    let action = if cancelled {
        Change::Cancel
    } else {
        Change::Start
    };
    store.change(owner, id, current.revision(), action).await?;
    Ok(!cancelled)
}

async fn record<S: Store + Send + Sync + 'static>(
    shared: &Arc<Shared<S>>,
    owner: &Owner,
    id: &ExecutionId,
    event: StreamEvent,
) -> Supervised<(), S::Error> {
    change(shared, owner, id, move |_| {
        Change::Observe(Box::new(event.clone()))
    })
    .await
    .map(drop)
    .map_err(MutationError::into_runtime)
}

async fn settle<S: Store + Send + Sync + 'static>(
    shared: &Arc<Shared<S>>,
    owner: &Owner,
    id: &ExecutionId,
    outcome: Outcome,
) -> Supervised<(), S::Error> {
    change(shared, owner, id, move |_| Change::Settle(outcome))
        .await
        .map(drop)
        .map_err(MutationError::into_runtime)
}

enum MutationError<E> {
    ResultCapacity,
    Runtime(SupervisionError<E>),
}

impl<E> MutationError<E> {
    fn into_runtime(self) -> SupervisionError<E> {
        match self {
            Self::ResultCapacity => SupervisionError::Corrupt,
            Self::Runtime(error) => error,
        }
    }
}

async fn change<S: Store + Send + Sync + 'static>(
    shared: &Arc<Shared<S>>,
    owner: &Owner,
    id: &ExecutionId,
    make: impl Fn(&Snapshot) -> Change + Send + 'static,
) -> Result<Snapshot, MutationError<S::Error>> {
    for _ in 0..3 {
        let current = shared
            .store
            .snapshot(owner, id)
            .await
            .map_err(|error| MutationError::Runtime(store_error(error)))?;
        let action = make(&current);
        let observes = matches!(&action, Change::Observe(_));
        let retains_result = matches!(&action, Change::CompleteWithResult(_));
        match shared
            .store
            .change(owner, id, current.revision(), action)
            .await
        {
            Ok(committed) => {
                shared.changed.notify_waiters();
                return Ok(committed);
            }
            Err(StoreError::Conflict) => (),
            Err(StoreError::Limit) if observes => {
                return Err(MutationError::Runtime(SupervisionError::ObservationLimit));
            }
            Err(StoreError::ResultCapacity) if retains_result => {
                return Err(MutationError::ResultCapacity);
            }
            Err(error) => return Err(MutationError::Runtime(store_error(error))),
        }
    }
    Err(MutationError::Runtime(SupervisionError::Conflict))
}
