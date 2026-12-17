//! Drives bounded ingress and drains each owned execution at shutdown.

use crate::{Admission, ExecutionId, Owner, Store, Submission};
use norte_core::{ModelRequest, StreamLimits};
use std::sync::Arc;
use tokio::{
    sync::{mpsc, oneshot},
    task::{JoinError, JoinSet},
};
use tokio_util::sync::CancellationToken;

use super::{
    BoundModel, Shared, Submit, Supervised, SupervisionError, Supervisor, Work, execution,
    store_error,
};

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
        binding: BoundModel,
        generation: ModelRequest,
    ) -> Supervised<ExecutionId, S::Error> {
        match self
            .generate(owner, request, binding, generation, None, None)
            .await?
        {
            Admission::Fresh(id) | Admission::Replay(id) => Ok(id),
        }
    }

    pub(super) async fn generate(
        &self,
        owner: &Owner,
        request: Submission,
        binding: BoundModel,
        generation: ModelRequest,
        link: Option<super::inference::Link>,
        previous: Option<[u8; 32]>,
    ) -> Supervised<Admission, S::Error> {
        self.shared.authorize(owner)?;
        if !binding.accepts(&generation, previous) {
            return Err(SupervisionError::Binding);
        }
        if !stream_within_bounds(generation.limits) {
            return Err(SupervisionError::Limits);
        }
        let request = binding
            .commitment(&request)
            .map_err(|_| SupervisionError::Binding)?;
        self.enqueue(
            owner,
            request,
            Work::Generation(binding, Box::new(generation), link),
        )
        .await
    }

    pub(super) async fn enqueue(
        &self,
        owner: &Owner,
        request: Submission,
        work: Work,
    ) -> Supervised<Admission, S::Error> {
        let capacity = match &work {
            Work::Generation(..) => &self.shared.capacity,
            Work::Behavior(_) => &self.shared.behaviors,
        };
        let lease = match Arc::clone(capacity).try_acquire_owned() {
            Ok(lease) => lease,
            Err(_) if self.inbox.is_closed() => return Err(SupervisionError::Closed),
            Err(_) => {
                drop(work);
                return self.replay_only(owner, &request).await;
            }
        };
        let (reply, receipt) = oneshot::channel();
        let submit = Submit {
            owner: owner.clone(),
            request,
            work,
            lease,
            reply,
        };
        match self.inbox.try_send(submit) {
            Ok(()) => receipt.await.map_err(|_| SupervisionError::Unknown)?,
            Err(mpsc::error::TrySendError::Closed(_)) => Err(SupervisionError::Closed),
            Err(mpsc::error::TrySendError::Full(submit)) => {
                // Another class of work may occupy ingress even with a free permit.
                let Submit {
                    request,
                    lease,
                    work,
                    reply,
                    ..
                } = submit;
                drop(lease);
                drop(work);
                drop(reply);
                self.replay_only(owner, &request).await
            }
        }
    }

    async fn replay_only(
        &self,
        owner: &Owner,
        request: &Submission,
    ) -> Supervised<Admission, S::Error> {
        self.shared
            .store
            .receipt(owner, request)
            .await
            .map_err(store_error)?
            .map(Admission::Replay)
            .ok_or(SupervisionError::Limit)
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
    run: Arc<super::Active>,
}

impl<S> Drop for ActiveRun<S> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.owner.active.lock()
            && active
                .get(&self.id)
                .is_some_and(|run| Arc::ptr_eq(run, &self.run))
        {
            active.remove(&self.id);
        }
        self.run.changed.notify_waiters();
    }
}

pub(super) async fn drive<S: Store + Send + Sync + 'static>(
    shared: Arc<Shared<S>>,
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
                Some(submit) => dispatch(&shared, &stop, &mut running, submit).await,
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
        matches!(
            self,
            Self::Inference(_) | Self::IncompleteInference | Self::ObservationLimit
        )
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

async fn dispatch<S: Store + Send + Sync + 'static>(
    shared: &Arc<Shared<S>>,
    stop: &CancellationToken,
    running: &mut JoinSet<Supervised<(), S::Error>>,
    submit: Submit<S::Error>,
) {
    let Submit {
        owner,
        request,
        mut work,
        lease,
        reply,
    } = submit;
    let link = match &mut work {
        Work::Generation(_, _, link) => link.take(),
        Work::Behavior(_) => None,
    };
    // The final grant check orders this local admission before subsequent revocation.
    // Revocation never rolls back a previously authorized external effect.
    if link.as_ref().is_some_and(super::inference::Link::closed) {
        drop(lease);
        let _ = reply.send(Err(SupervisionError::Missing));
        return;
    }
    let admission = shared
        .store
        .admit(&owner, &request)
        .await
        .map_err(store_error);
    match admission {
        Ok(Admission::Fresh(id)) => {
            let token = link
                .as_ref()
                .map_or_else(|| stop.child_token(), |child| child.stop.clone());
            let run = Arc::new(super::Active {
                stop: token,
                changed: tokio::sync::Notify::new(),
            });
            let registered =
                shared
                    .active
                    .lock()
                    .is_ok_and(|mut active| match active.entry(id.clone()) {
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            entry.insert(Arc::clone(&run));
                            true
                        }
                        std::collections::hash_map::Entry::Occupied(_) => false,
                    });
            if !registered {
                let _ = reply.send(Err(SupervisionError::Unknown));
                return;
            }
            let guard = ActiveRun {
                owner: Arc::clone(shared),
                id: id.clone(),
                run,
            };
            running.spawn(async move {
                let result =
                    execution::run(&guard.owner, &owner, &guard.id, work, &guard.run.stop).await;
                drop(guard);
                drop(lease);
                match (link, result?) {
                    (_, Some(execution::Delivery::Behavior(send))) => send(),
                    (Some(child), Some(execution::Delivery::Inference(output))) => {
                        let _ = child.output.send(output);
                    }
                    _ => (),
                }
                Ok(())
            });
            let _ = reply.send(Ok(Admission::Fresh(id)));
        }
        response @ (Ok(Admission::Replay(_)) | Err(_)) => {
            // No worker owns this slot. A reply can wake the next admission inline.
            drop(lease);
            let _ = reply.send(response);
        }
    }
}
