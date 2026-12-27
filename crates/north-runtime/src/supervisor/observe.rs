//! Observation does not own execution, and missing task ownership is explicit.

use crate::{Cursor, ExecutionId, Observation, Owner, State, Store};

use std::{cmp::Ordering, sync::Arc};

use super::{Shared, Supervised, SupervisionError, Supervisor, store_error};

enum Sample {
    Ready(Option<(Cursor, Observation)>),
    Pending,
}

/// Read committed observations without authority to submit or cancel work.
///
/// Disclosure is still subject to the host's authorization.
///
/// ```compile_fail
/// use north_runtime::{ExecutionId, Owner, Store, supervisor::ObservationReader};
/// async fn cancel<S: Store + Send + Sync + 'static>(
///     reader: &ObservationReader<S>, owner: &Owner, id: &ExecutionId
/// ) {
///     reader.cancel(owner, id).await;
/// }
/// ```
pub struct ObservationReader<S: Store> {
    shared: Arc<Shared<S>>,
}

impl<S: Store> Supervisor<S> {
    /// Issue a scoped capability limited to reading committed observations.
    #[must_use]
    pub fn observations(&self) -> ObservationReader<S> {
        ObservationReader {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl<S: Store + Send + Sync + 'static> ObservationReader<S> {
    /// Fetch the next committed observation, waiting for progress when owned.
    /// Each observer maintains its own cursor; reads do not acknowledge events.
    /// Returns `None` only after the terminal state has no event after the cursor.
    ///
    /// # Errors
    /// Reports scope or persistence errors, invalid cursors, or unknown state
    /// when nonterminal work has no worker and no observation left to deliver.
    pub async fn next(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        cursor: Cursor,
    ) -> Supervised<Option<(Cursor, Observation)>, S::Error> {
        self.shared.authorize(owner)?;
        loop {
            let run = self.shared.active(id)?;
            if let Some(run) = run.as_ref() {
                let wake = run.changed.notified();
                tokio::pin!(wake);
                wake.as_mut().enable();
                let sample = self.sample(owner, id, cursor).await;
                if !self
                    .shared
                    .active(id)?
                    .is_some_and(|current| Arc::ptr_eq(run, &current))
                {
                    continue;
                }
                if let Sample::Ready(next) = sample? {
                    return Ok(next);
                }
                wake.await;
            } else {
                let sample = self.sample(owner, id, cursor).await;
                if self.shared.active(id)?.is_some() {
                    continue;
                }
                if let Sample::Ready(next) = sample? {
                    return Ok(next);
                }
                // A run could have completed while the initial sample was in
                // flight. Resample after observing that no run owns the ID.
                let sample = self.sample(owner, id, cursor).await;
                if self.shared.active(id)?.is_some() {
                    continue;
                }
                if let Sample::Ready(next) = sample? {
                    return Ok(next);
                }
                return Err(SupervisionError::Unknown);
            }
        }
    }

    /// Persists durable acknowledgment of observations for `id`, releasing
    /// the observation-ack reclamation barrier and retrying eligible retirement.
    ///
    /// # Errors
    /// Reports scope authorization or store failures.
    pub async fn acknowledge_observations(
        &self,
        owner: &Owner,
        id: &ExecutionId,
    ) -> Supervised<(), S::Error> {
        self.shared.authorize(owner)?;
        self.shared
            .store
            .acknowledge_observations(owner, id)
            .await
            .map_err(store_error)?;
        if let Some(coordinator) = &self.shared.epoch
            && let Some(scope) = coordinator.acknowledge_observation(id)
        {
            let session = match scope {
                super::epoch::Unpinned::Session(ref sid) => Some(sid),
                super::epoch::Unpinned::Sessionless => None,
            };
            let _ = coordinator
                .reclaim_eligible(&self.shared.store, owner, session)
                .await;
        }
        Ok(())
    }

    async fn sample(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        cursor: Cursor,
    ) -> Supervised<Sample, S::Error> {
        let store = &self.shared.store;
        if let Some(next) = store.next(owner, id, cursor).await.map_err(store_error)? {
            return Ok(Sample::Ready(Some(next)));
        }
        let snapshot = store.snapshot(owner, id).await.map_err(store_error)?;
        match snapshot.cursor().cmp(&cursor) {
            Ordering::Less => Err(SupervisionError::Corrupt),
            Ordering::Equal if matches!(snapshot.state(), State::Terminal(_)) => {
                Ok(Sample::Ready(None))
            }
            Ordering::Equal => Ok(Sample::Pending),
            Ordering::Greater => {
                // A commit advanced the store after the empty read.
                // Resume at the caller's cursor, not at the new snapshot.
                let next = store
                    .next(owner, id, cursor)
                    .await
                    .map_err(store_error)?
                    .ok_or(SupervisionError::Corrupt)?;
                Ok(Sample::Ready(Some(next)))
            }
        }
    }
}
