//! Cancellation tasks progress independently of the admission inbox.
use std::{
    future::Future,
    num::NonZeroUsize,
    sync::{Arc, Mutex},
};

use tokio::{sync::Semaphore, task::JoinHandle};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

use crate::{Change, ExecutionId, Owner, State, Store, StoreError};

use super::{Supervised, SupervisionError, Supervisor, store_error};

pub(super) struct CancellationTasks {
    // Serialize registration against close. The gate is never held across an await.
    tracker: Mutex<TaskTracker>,
    permits: Arc<Semaphore>,
    stop: CancellationToken,
}

impl CancellationTasks {
    pub(super) fn new(capacity: NonZeroUsize, stop: CancellationToken) -> Self {
        Self {
            tracker: Mutex::new(TaskTracker::new()),
            permits: Arc::new(Semaphore::new(capacity.get())),
            stop,
        }
    }

    fn spawn<E: Send + 'static>(
        &self,
        future: impl Future<Output = Supervised<(), E>> + Send + 'static,
    ) -> Supervised<JoinHandle<Supervised<(), E>>, E> {
        let tracker = self.tracker.lock().map_err(|_| SupervisionError::Unknown)?;
        if tracker.is_closed() || self.stop.is_cancelled() {
            return Err(SupervisionError::CancellationClosed);
        }
        let permit = Arc::clone(&self.permits)
            .try_acquire_owned()
            .map_err(|_| SupervisionError::CancellationLimit)?;
        Ok(tracker.spawn(async move {
            let _permit = permit;
            future.await
        }))
    }

    pub(super) fn close(&self) -> TaskTracker {
        let tracker = self
            .tracker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _newly_closed = tracker.close();
        tracker.clone()
    }
}

impl<S: Store + Send + Sync + 'static> Supervisor<S> {
    /// Commit a cancellation request before signaling the worker.
    ///
    /// After task registration, dropping the caller does not interrupt
    /// delivery of a confirmed cancellation to the live execution.
    ///
    /// # Errors
    /// Reports scope, saturation, shutdown, or persistence failure.
    /// Cancellation does not undo external effects.
    pub async fn cancel(&self, owner: &Owner, id: &ExecutionId) -> Supervised<(), S::Error> {
        self.shared.authorize(owner)?;
        let (caller, target) = (owner.clone(), id.clone());
        let shared = Arc::clone(&self.shared);
        self.shared
            .cancellations
            .spawn(async move {
                commit_cancel(&shared.store, &caller, &target)
                    .await
                    .map_err(store_error)?;
                let signal = shared.token(&target).map(|token| {
                    if let Some(token) = token {
                        token.cancel();
                    }
                });
                shared.changed.notify_waiters();
                signal
            })?
            .await?
    }
}

async fn commit_cancel<S: Store>(
    store: &S,
    owner: &Owner,
    id: &ExecutionId,
) -> Result<(), StoreError<S::Error>> {
    for _ in 0..3 {
        let current = store.snapshot(owner, id).await?;
        if matches!(current.state(), State::Terminal(_) | State::Cancelling) {
            return Ok(());
        }
        match store
            .change(owner, id, current.revision(), Change::Cancel)
            .await
        {
            Ok(_) => return Ok(()),
            Err(StoreError::Conflict) => (),
            Err(error) => return Err(error),
        }
    }
    Err(StoreError::Conflict)
}

#[tokio::test]
async fn close_rejects_registration_but_tracks_accepted_work()
-> Result<(), Box<dyn std::error::Error>> {
    let stop = CancellationToken::new();
    let tasks = CancellationTasks::new(NonZeroUsize::MIN, stop);
    let (release, hold) = tokio::sync::oneshot::channel();
    let first = tasks.spawn(async move {
        hold.await
            .map_err(|_| SupervisionError::<std::io::Error>::Unknown)
    })?;
    drop(first);
    assert!(matches!(
        tasks.spawn(async { Ok::<_, SupervisionError<std::io::Error>>(()) }),
        Err(SupervisionError::CancellationLimit)
    ));
    let tracker = tasks.close();
    assert_eq!(tracker.len(), 1);
    assert!(matches!(
        tasks.spawn(async { Ok::<_, SupervisionError<std::io::Error>>(()) }),
        Err(SupervisionError::CancellationClosed)
    ));
    release
        .send(())
        .map_err(|()| "registered cancellation was dropped")?;
    tokio::time::timeout(std::time::Duration::from_secs(2), tracker.wait()).await?;
    Ok(())
}
