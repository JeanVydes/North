//! Run one admitted generation and retain the native SDK evidence.

use crate::{Change, ExecutionId, Outcome, Owner, State, Store, StoreError};
use futures_util::StreamExt;
use norte_core::{FinishReason, Model, ModelRequest, StreamAccumulator, StreamEvent};
use std::{sync::Arc, time::Duration};
use tokio::time::{Instant, timeout_at};
use tokio_util::sync::CancellationToken;

use super::{Shared, Supervised, SupervisionError, Supervisor};

const MAX_EVENTS: usize = 16_384;
const MAX_GENERATION_TIME: Duration = Duration::from_secs(120);

impl<S: Store + Send + Sync + 'static> Supervisor<S> {
    /// Commit a cancellation request before signaling the worker.
    ///
    /// After dispatch to storage, dropping the caller does not interrupt
    /// delivery of a confirmed cancellation to the live execution.
    ///
    /// # Errors
    /// Reports scope or persistence failures and exhausted revision conflicts.
    /// Cancellation does not undo external effects.
    pub async fn cancel(&self, owner: &Owner, id: &ExecutionId) -> Supervised<(), S::Error> {
        self.shared.authorize(owner)?;
        let (caller, target) = (owner.clone(), id.clone());
        let shared = Arc::clone(&self.shared);
        self.shared
            .access(move |store| {
                commit_cancel(store, &caller, &target)?;
                let signal = shared.token(&target).map(|token| {
                    if let Some(token) = token {
                        token.cancel();
                    }
                });
                shared.changed.notify_waiters();
                Ok(signal)
            })
            .await?
    }
}

fn commit_cancel<S: Store>(
    store: &S,
    owner: &Owner,
    id: &ExecutionId,
) -> Result<(), StoreError<S::Error>> {
    for _ in 0..3 {
        let current = store.snapshot(owner, id)?;
        if matches!(current.state(), State::Terminal(_) | State::Cancelling) {
            return Ok(());
        }
        match store.change(owner, id, current.revision(), Change::Cancel) {
            Ok(_) => return Ok(()),
            Err(StoreError::Conflict) => (),
            Err(error) => return Err(error),
        }
    }
    Err(StoreError::Conflict)
}

pub(super) async fn run<S: Store + Send + Sync + 'static, M: Model>(
    shared: &Arc<Shared<S>>,
    model: &M,
    owner: &Owner,
    id: &ExecutionId,
    request: ModelRequest,
    stop: &CancellationToken,
) -> Supervised<(), S::Error> {
    if !begin(shared, owner, id, stop).await? {
        return Ok(());
    }
    if stop.is_cancelled() {
        // No model future has been polled.
        return settle(shared, owner, id, Outcome::Cancelled).await;
    }
    match generation(shared, model, owner, id, request, stop).await {
        Ok(outcome) => settle(shared, owner, id, outcome).await,
        Err(error) => {
            // Do not claim a known provider rejection or success on a codec,
            // transport, timeout or observation failure after Start.
            settle(shared, owner, id, Outcome::Indeterminate).await?;
            Err(error)
        }
    }
}

async fn generation<S: Store + Send + Sync + 'static, M: Model>(
    shared: &Arc<Shared<S>>,
    model: &M,
    owner: &Owner,
    id: &ExecutionId,
    request: ModelRequest,
    stop: &CancellationToken,
) -> Supervised<Outcome, S::Error> {
    let deadline = Instant::now()
        .checked_add(MAX_GENERATION_TIME)
        .ok_or(SupervisionError::IncompleteInference)?;
    let mut fold = StreamAccumulator::new(request.limits);
    // Opening a stream can send a request before the future resolves.
    // Cancellation after entering this race cannot prove no dispatch.
    let mut stream = tokio::select! {
        biased;
        () = stop.cancelled() => return Ok(Outcome::Indeterminate),
        result = timeout_at(deadline, model.stream(request)) => translate(result)?,
    };
    let mut finished = false;
    for received in 0..=MAX_EVENTS {
        let event = tokio::select! {
            biased;
            () = stop.cancelled() => return Ok(Outcome::Indeterminate),
            result = timeout_at(deadline, stream.next()) => result
                .map_err(|_| SupervisionError::IncompleteInference)?,
        };
        let Some(event) = event else {
            if !finished {
                return Err(SupervisionError::IncompleteInference);
            }
            let result = fold.finish().map_err(SupervisionError::Inference)?;
            return match result.finish_reason {
                Some(FinishReason::Cancelled) => Ok(Outcome::Cancelled),
                Some(_) => Ok(Outcome::Completed),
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
    model: &impl Model,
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
    let (caller, target, stop) = (owner.clone(), id.clone(), stop.clone());
    let permit = shared
        .access(move |store| {
            let current = store.snapshot(&caller, &target)?;
            if current.state() != State::Admitted {
                return Ok(false);
            }
            let cancelled = stop.is_cancelled();
            let action = if cancelled {
                Change::Cancel
            } else {
                Change::Start
            };
            store.change(&caller, &target, current.revision(), action)?;
            Ok(!cancelled)
        })
        .await;
    shared.changed.notify_waiters();
    match permit {
        Err(SupervisionError::Conflict) => Ok(false),
        result => result,
    }
}

async fn record<S: Store + Send + Sync + 'static>(
    shared: &Arc<Shared<S>>,
    owner: &Owner,
    id: &ExecutionId,
    event: StreamEvent,
) -> Supervised<(), S::Error> {
    change(shared, owner, id, move || {
        Change::Observe(Box::new(event.clone()))
    })
    .await
}

async fn settle<S: Store + Send + Sync + 'static>(
    shared: &Arc<Shared<S>>,
    owner: &Owner,
    id: &ExecutionId,
    outcome: Outcome,
) -> Supervised<(), S::Error> {
    change(shared, owner, id, move || Change::Settle(outcome)).await
}

async fn change<S: Store + Send + Sync + 'static>(
    shared: &Arc<Shared<S>>,
    owner: &Owner,
    id: &ExecutionId,
    make: impl Fn() -> Change + Send + 'static,
) -> Supervised<(), S::Error> {
    let (owner, id) = (owner.clone(), id.clone());
    shared
        .access(move |store| {
            for _ in 0..3 {
                let current = store.snapshot(&owner, &id)?;
                match store.change(&owner, &id, current.revision(), make()) {
                    Ok(_) => return Ok(()),
                    Err(StoreError::Conflict) => (),
                    Err(error) => return Err(error),
                }
            }
            Err(StoreError::Conflict)
        })
        .await?;
    shared.changed.notify_waiters();
    Ok(())
}
