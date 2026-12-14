//! Drives bounded ingress and drains each owned execution at shutdown.

use crate::{Admission, ExecutionId, Owner, Store, Submission};
use norte_core::{Model, ModelRequest, StreamLimits};
use std::sync::Arc;
use tokio::{
    sync::{mpsc, oneshot},
    task::{JoinError, JoinSet},
};
use tokio_util::sync::CancellationToken;

use super::{Shared, Submit, Supervised, SupervisionError, Supervisor, execution};

impl<S: Store + Send + Sync + 'static> Supervisor<S> {
    /// Persist a scoped generation before dispatch, or return its existing receipt.
    ///
    /// The host must bind the fingerprint in `request` to the validated model,
    /// effective SDK request, and authority scope. Dropping the caller does not
    /// cancel admitted work. An unknown receipt does not prove admission failed.
    /// Each stream limit must be at most its Norte SDK default; accepted limits
    /// are preserved exactly.
    ///
    /// # Errors
    /// Reports scope, binding mismatch, invalid stream bounds, admission
    /// capacity, state conflicts, storage, or task failures.
    pub async fn submit(
        &self,
        owner: &Owner,
        request: Submission,
        generation: ModelRequest,
    ) -> Supervised<ExecutionId, S::Error> {
        self.shared.authorize(owner)?;
        if generation.model != self.shared.model {
            return Err(SupervisionError::Binding);
        }
        if !stream_within_bounds(generation.limits) {
            return Err(SupervisionError::Limits);
        }
        let lease = match Arc::clone(&self.shared.capacity).try_acquire_owned() {
            Ok(lease) => lease,
            Err(_) if self.inbox.is_closed() => return Err(SupervisionError::Closed),
            Err(_) => {
                let owner = owner.clone();
                return self
                    .shared
                    .access(move |store| store.receipt(&owner, &request))
                    .await?
                    .ok_or(SupervisionError::Limit);
            }
        };
        let (reply, receipt) = oneshot::channel();
        let submit = Submit {
            owner: owner.clone(),
            request,
            generation,
            lease,
            reply,
        };
        self.inbox.try_send(submit).map_err(|error| match error {
            mpsc::error::TrySendError::Closed(_) => SupervisionError::Closed,
            mpsc::error::TrySendError::Full(_) => SupervisionError::Limit,
        })?;
        receipt.await.map_err(|_| SupervisionError::Unknown)?
    }
}

fn stream_within_bounds(requested: StreamLimits) -> bool {
    let ceiling = StreamLimits::default();
    requested.max_part_bytes <= ceiling.max_part_bytes
        && requested.max_total_bytes <= ceiling.max_total_bytes
        && requested.max_parts <= ceiling.max_parts
        && requested.max_continuity_bytes <= ceiling.max_continuity_bytes
}

struct ActiveRun<S> {
    owner: Arc<Shared<S>>,
    id: ExecutionId,
}

impl<S> Drop for ActiveRun<S> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.owner.active.lock() {
            active.remove(&self.id);
        }
        self.owner.changed.notify_waiters();
    }
}

pub(super) async fn drive<S: Store + Send + Sync + 'static, M: Model + 'static>(
    shared: Arc<Shared<S>>,
    model: Arc<M>,
    mut inbox: mpsc::Receiver<Submit<S::Error>>,
    stop: CancellationToken,
) -> Supervised<(), S::Error> {
    let mut running = JoinSet::new();
    let mut failure = None;
    loop {
        tokio::select! {
            biased;
            () = stop.cancelled() => break,
            Some(done) = running.join_next(), if !running.is_empty() => {
                record_failure(&mut failure, done);
            },
            command = inbox.recv() => match command {
                Some(submit) => dispatch(&shared, &model, &stop, &mut running, submit).await,
                None => break,
            },
        }
    }
    inbox.close();
    drop(inbox);
    stop.cancel();
    let drained = shared.cancellations.close();
    while let Some(done) = running.join_next().await {
        record_failure(&mut failure, done);
    }
    drained.wait().await;
    failure.map_or(Ok(()), Err)
}

impl<E> SupervisionError<E> {
    /// Whether the error describes generation evidence after committing an
    /// indeterminate outcome, rather than a failure to drain or store state.
    #[must_use]
    pub const fn is_settled_inference_failure(&self) -> bool {
        matches!(self, Self::Inference(_) | Self::IncompleteInference)
    }
}

fn record_failure<E>(
    first: &mut Option<SupervisionError<E>>,
    done: Result<Supervised<(), E>, JoinError>,
) {
    let result = done
        .map_err(SupervisionError::from)
        .and_then(std::convert::identity);
    if let Err(error) = result
        && first.as_ref().is_none_or(|prior| {
            prior.is_settled_inference_failure() && !error.is_settled_inference_failure()
        })
    {
        *first = Some(error);
    }
}

async fn dispatch<S: Store + Send + Sync + 'static, M: Model + 'static>(
    shared: &Arc<Shared<S>>,
    model: &Arc<M>,
    stop: &CancellationToken,
    running: &mut JoinSet<Supervised<(), S::Error>>,
    submit: Submit<S::Error>,
) {
    let Submit {
        owner,
        request,
        generation,
        lease,
        reply,
    } = submit;
    let caller = owner.clone();
    let admission = shared
        .access(move |store| store.admit(&caller, &request))
        .await;
    match admission {
        Ok(Admission::Fresh(id)) => {
            let token = stop.child_token();
            if let Ok(mut active) = shared.active.lock() {
                active.insert(id.clone(), token.clone());
            } else {
                let _ = reply.send(Err(SupervisionError::Unknown));
                return;
            }
            let guard = ActiveRun {
                owner: Arc::clone(shared),
                id: id.clone(),
            };
            let model = Arc::clone(model);
            running.spawn(async move {
                let result =
                    execution::run(&guard.owner, &*model, &owner, &guard.id, generation, &token)
                        .await;
                drop(guard);
                drop(lease);
                result
            });
            let _ = reply.send(Ok(id));
        }
        Ok(Admission::Replay(id)) => {
            let _ = reply.send(Ok(id));
        }
        Err(error) => {
            let _ = reply.send(Err(error));
        }
    }
}
