//! Bounded supervision over host-owned persistence and Norte SDK inference.

mod dispatcher;
mod execution;
mod observe;

use crate::{
    Change, ExecutionId, Fingerprint, Owner, RequestKey, SessionId, State, Store, StoreError,
    Submission,
};
use norte_core::{Model, ModelRef, ModelRequest};
use std::{
    collections::HashMap,
    fmt,
    num::NonZeroUsize,
    sync::{Arc, Mutex},
};
use thiserror::Error;
use tokio::{
    sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc, oneshot},
    task::{self, JoinError, JoinHandle},
};
use tokio_util::sync::CancellationToken;

/// Supervisor failures distinguish unavailable state from unknown outcomes.
/// Formatting redacts sources. Inspect sources only within the trusted host.
#[derive(Error)]
pub enum SupervisionError<E> {
    /// Execution or session is missing or outside the authorized owner.
    #[error("missing or invisible resource")]
    Missing,
    /// The request or transition conflicts with current state.
    #[error("conflicting precondition")]
    Conflict,
    /// The generation names a model other than the configured SDK binding.
    #[error("inference binding mismatch")]
    Binding,
    /// The requested SDK stream limits exceed this supervisor's envelope.
    #[error("inference stream limits exceed the supported bounds")]
    Limits,
    /// Admission or persistence capacity is exhausted.
    #[error("admission capacity exhausted")]
    Limit,
    /// Stored state failed integrity checks.
    #[error("state failed integrity checks")]
    Corrupt,
    /// The supervisor no longer accepts queued submissions.
    #[error("the supervisor is closed")]
    Closed,
    /// The outcome cannot be confirmed; do not assume no effect.
    #[error("the outcome is indeterminate")]
    Unknown,
    /// The adapter reported an operational failure with a typed cause.
    #[error("storage unavailable")]
    Store(#[source] E),
    /// The SDK reported an inference failure with a typed cause.
    #[error("inference failed")]
    Inference(#[source] norte_core::Error),
    /// The stream ended without its required native Finish event.
    #[error("inference stream ended without a finish")]
    IncompleteInference,
    /// A supervised task failed to complete.
    #[error("supervised task failed")]
    Task(#[from] JoinError),
}

impl<E> fmt::Debug for SupervisionError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

#[test]
fn debug_redacts_inference_source() {
    use std::error::Error as _;
    let native = norte_core::Error::Codec("private SDK diagnostic".into());
    let error = SupervisionError::<std::io::Error>::Inference(native);
    assert_eq!(format!("{error:#?}"), "inference failed");
    let source = error.source();
    assert!(source.is_some_and(<dyn std::error::Error>::is::<norte_core::Error>));
}

fn store_error<E: std::error::Error + Send + Sync + 'static>(
    source: StoreError<E>,
) -> SupervisionError<E> {
    match source {
        StoreError::Missing => SupervisionError::Missing,
        StoreError::Conflict => SupervisionError::Conflict,
        StoreError::Limit => SupervisionError::Limit,
        StoreError::Corrupt => SupervisionError::Corrupt,
        StoreError::Backend(source) => SupervisionError::Store(source),
    }
}

type Supervised<T, E> = Result<T, SupervisionError<E>>;

struct Shared<S> {
    owner: Owner,
    model: ModelRef,
    store: S,
    changed: Notify,
    active: Mutex<HashMap<ExecutionId, CancellationToken>>,
    capacity: Arc<Semaphore>,
}

impl<S: Store + Send + Sync + 'static> Shared<S> {
    async fn access<T>(
        self: &Arc<Self>,
        f: impl FnOnce(&S) -> Result<T, StoreError<S::Error>> + Send + 'static,
    ) -> Supervised<T, S::Error>
    where
        T: Send + 'static,
    {
        let state = Arc::clone(self);
        task::spawn_blocking(move || f(&state.store))
            .await?
            .map_err(store_error)
    }

    fn authorize(&self, owner: &Owner) -> Supervised<(), S::Error> {
        if owner == &self.owner {
            Ok(())
        } else {
            Err(SupervisionError::Missing)
        }
    }

    fn token(&self, id: &ExecutionId) -> Supervised<Option<CancellationToken>, S::Error> {
        let active = self.active.lock().map_err(|_| SupervisionError::Unknown)?;
        Ok(active.get(id).cloned())
    }
}

struct Submit<E> {
    owner: Owner,
    request: Submission,
    generation: ModelRequest,
    lease: OwnedSemaphorePermit,
    reply: oneshot::Sender<Supervised<ExecutionId, E>>,
}

/// Shared handle to one generation supervisor for a scoped store and SDK model.
///
/// The embedding host authenticates and authorizes requests before use.
/// Equality with the configured owner is an additional scope check, not a
/// grant. Clones share ingress, work, and capacity. Dropping one handle does
/// not cancel work. The host owns shutdown and joins the worker from [`Self::start`].
pub struct Supervisor<S: Store> {
    shared: Arc<Shared<S>>,
    inbox: mpsc::Sender<Submit<S::Error>>,
}

impl<S: Store> Clone for Supervisor<S> {
    fn clone(&self) -> Self {
        Self {
            shared: Arc::clone(&self.shared),
            inbox: self.inbox.clone(),
        }
    }
}

impl<S: Store + Send + Sync + 'static> Supervisor<S> {
    /// Reconcile bounded unfinished work, then start one dispatch owner.
    ///
    /// Call from a Tokio runtime with exclusive ownership of this store scope.
    /// Capacity bounds queued and admitted work, not the number of observers.
    /// Cancel `stop` and await the worker to shut down. Dropping the join
    /// handle alone does not stop the worker.
    ///
    /// # Errors
    /// Reports inadmissible capacity or failure to reconcile the scope. After
    /// shutdown and drain, the worker reports its first supervision failure.
    pub async fn start<M: Model + 'static>(
        store: S,
        model: M,
        owner: &Owner,
        capacity: NonZeroUsize,
        recovery_bound: NonZeroUsize,
        stop: CancellationToken,
    ) -> Supervised<(Self, JoinHandle<Supervised<(), S::Error>>), S::Error> {
        if capacity.get() > Semaphore::MAX_PERMITS {
            return Err(SupervisionError::Limit);
        }
        let shared = Arc::new(Shared {
            owner: owner.clone(),
            model: model.reference().clone(),
            store,
            changed: Notify::new(),
            active: Mutex::new(HashMap::new()),
            capacity: Arc::new(Semaphore::new(capacity.get())),
        });
        let owner = owner.clone();
        shared
            .access(move |store| crate::recover(store, &owner, recovery_bound))
            .await?;
        let (inbox, reader) = mpsc::channel(capacity.get());
        let worker = tokio::spawn(dispatcher::drive(
            Arc::clone(&shared),
            Arc::new(model),
            reader,
            stop,
        ));
        Ok((Self { shared, inbox }, worker))
    }

    /// Create an owned session or replay its exact receipt.
    ///
    /// # Errors
    /// Reports failed scope, precondition, or persistence checks.
    pub async fn create(
        &self,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        session: &SessionId,
    ) -> Supervised<SessionId, S::Error> {
        self.shared.authorize(owner)?;
        let (owner, key, fingerprint, session) = (
            owner.clone(),
            key.clone(),
            fingerprint.clone(),
            session.clone(),
        );
        self.shared
            .access(move |store| store.create(&owner, &key, &fingerprint, &session))
            .await
    }

    /// Check whether an owned session is still open.
    ///
    /// # Errors
    /// Reports a scope or persistence failure, not false absence.
    pub async fn exists(&self, owner: &Owner, session: &SessionId) -> Supervised<bool, S::Error> {
        self.shared.authorize(owner)?;
        let (owner, session) = (owner.clone(), session.clone());
        self.shared
            .access(move |store| store.exists(&owner, &session))
            .await
    }

    /// Close an owned session without modifying unrelated work.
    ///
    /// # Errors
    /// Reports missing ownership, pending work, or persistence failure.
    pub async fn close(&self, owner: &Owner, session: &SessionId) -> Supervised<(), S::Error> {
        self.shared.authorize(owner)?;
        let (owner, session) = (owner.clone(), session.clone());
        self.shared
            .access(move |store| store.close(&owner, &session))
            .await
    }

    /// Verify membership in an open owned session without granting access.
    ///
    /// # Errors
    /// Reports an inability to check scope or persistence.
    pub async fn belongs_to_session(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        session: &SessionId,
    ) -> Supervised<bool, S::Error> {
        self.shared.authorize(owner)?;
        let (owner, id, session) = (owner.clone(), id.clone(), session.clone());
        self.shared
            .access(move |store| store.belongs_to_session(&owner, &id, &session))
            .await
    }

    /// Commit a cancellation request before signaling the worker.
    ///
    /// # Errors
    /// Reports scope or persistence failures and exhausted revision conflicts.
    /// Cancellation does not undo external effects.
    pub async fn cancel(&self, owner: &Owner, id: &ExecutionId) -> Supervised<(), S::Error> {
        self.shared.authorize(owner)?;
        let (caller, target) = (owner.clone(), id.clone());
        self.shared
            .access(move |store| {
                for _ in 0..3 {
                    let current = store.snapshot(&caller, &target)?;
                    if matches!(current.state(), State::Terminal(_) | State::Cancelling) {
                        return Ok(());
                    }
                    match store.change(&caller, &target, current.revision(), Change::Cancel) {
                        Ok(_) => return Ok(()),
                        Err(StoreError::Conflict) => (),
                        Err(error) => return Err(error),
                    }
                }
                Err(StoreError::Conflict)
            })
            .await?;
        if let Some(token) = self.shared.token(id)? {
            token.cancel();
        }
        self.shared.changed.notify_waiters();
        Ok(())
    }
}
