//! Observation does not own execution, and missing task ownership is explicit.

use crate::{Cursor, ExecutionId, Observation, Owner, State, Store, Submission};

use std::sync::Arc;

use super::{Shared, Supervised, SupervisionError, Supervisor, store_error};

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
    /// Read a committed admission receipt with the exact owner, scope, key and fingerprint.
    /// The proposed execution identity is ignored. A miss does not authorize dispatch.
    ///
    /// # Errors
    /// Reports scope, fingerprint conflict, or persistence errors.
    pub async fn receipt(
        &self,
        owner: &Owner,
        request: &Submission,
    ) -> Supervised<Option<ExecutionId>, S::Error> {
        self.shared.authorize(owner)?;
        self.shared
            .store
            .receipt(owner, request)
            .await
            .map_err(store_error)
    }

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
            let wake = self.shared.changed.notified();
            tokio::pin!(wake);
            wake.as_mut().enable();
            let store = &self.shared.store;
            let state = store
                .snapshot(owner, id)
                .await
                .map_err(store_error)?
                .state();
            let next = store.next(owner, id, cursor).await.map_err(store_error)?;
            if next.is_some() || matches!(state, State::Terminal(_)) {
                return Ok(next);
            }
            if matches!(state, State::Admitted | State::Active | State::Cancelling)
                && self.shared.token(id)?.is_none()
            {
                let snapshot = store.snapshot(owner, id).await.map_err(store_error)?;
                let next = store.next(owner, id, cursor).await.map_err(store_error)?;
                let ended = matches!(snapshot.state(), State::Terminal(_));
                if next.is_some() || ended {
                    return Ok(next);
                }
                return Err(SupervisionError::Unknown);
            }
            wake.await;
        }
    }
}
