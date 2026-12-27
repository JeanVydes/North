//! Bounded supervision over host-owned persistence and Norte SDK inference.

mod behavior;
mod binding;
mod cancellation;
mod dispatcher;
mod errors;
mod execution;
mod failure;
mod inference;
mod observe;
mod reclaim;
mod retained;
mod stream;
pub use behavior::{admit_behavior, admit_settling_behavior};
pub use binding::BoundModel;
pub use errors::SupervisionError;
pub use failure::{FailureCategory, GenerationFailure, GenerationOutcome, StreamOutcome};
pub use inference::{Inference, ParentScope, generate_supervised};
pub use observe::ObservationReader;
pub use retained::{BehaviorRequest, RetainedReader};
pub use stream::{SupervisedStream, generate_supervised_stream};

use crate::{
    Admission, ExecutionId, Fingerprint, Owner, RequestKey, SessionId, SessionKind, Store,
    Submission,
};
use errors::store_error;
use norte_core::ModelRequest;
use std::{
    collections::HashMap,
    num::NonZeroUsize,
    sync::{Arc, Mutex},
};
use tokio::{
    sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc, oneshot},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

type Supervised<T, E> = Result<T, SupervisionError<E>>;

struct Active {
    stop: CancellationToken,
    changed: Notify,
}

struct Shared<S> {
    owner: Owner,
    store: S,
    active: Mutex<HashMap<ExecutionId, Arc<Active>>>,
    capacity: Arc<Semaphore>,
    behaviors: Arc<Semaphore>,
    cancellations: cancellation::CancellationTasks,
}

impl<S: Store + Send + Sync + 'static> Shared<S> {
    fn authorize(&self, owner: &Owner) -> Supervised<(), S::Error> {
        if owner == &self.owner {
            Ok(())
        } else {
            Err(SupervisionError::Missing)
        }
    }

    fn active(&self, id: &ExecutionId) -> Supervised<Option<Arc<Active>>, S::Error> {
        let active = self.active.lock().map_err(|_| SupervisionError::Unknown)?;
        Ok(active.get(id).cloned())
    }

    fn notify(&self, id: &ExecutionId) -> Supervised<(), S::Error> {
        if let Some(run) = self.active(id)? {
            run.changed.notify_waiters();
        }
        Ok(())
    }
}

enum Work {
    Generation(BoundModel, Box<ModelRequest>, Option<inference::Link>),
    Behavior(behavior::Body),
}

struct Submit<E> {
    owner: Owner,
    request: Submission,
    work: Work,
    lease: OwnedSemaphorePermit,
    reply: oneshot::Sender<Supervised<Admission, E>>,
}

/// Shared handle to one execution supervisor for a scoped store.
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
    /// Capacity bounds each of generation work, behavior work and cancellations independently,
    /// not the number of observers.
    /// Cancel `stop` and await the worker to shut down. Dropping the join
    /// handle alone does not stop the worker.
    ///
    /// # Errors
    /// Reports inadmissible capacity or failure to reconcile the scope. After
    /// shutdown and drain, the worker reports its first supervision failure.
    pub async fn start(
        store: S,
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
            store,
            active: Mutex::new(HashMap::new()),
            capacity: Arc::new(Semaphore::new(capacity.get())),
            behaviors: Arc::new(Semaphore::new(capacity.get())),
            cancellations: cancellation::CancellationTasks::new(capacity, stop.clone()),
        });
        crate::recover(&shared.store, owner, recovery_bound)
            .await
            .map_err(store_error)?;
        let (inbox, reader) = mpsc::channel(capacity.get());
        let worker = tokio::spawn(dispatcher::drive(Arc::clone(&shared), reader, stop));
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
        agent: Option<&str>,
    ) -> Supervised<SessionId, S::Error> {
        self.shared.authorize(owner)?;
        let id = match agent {
            Some(agent) => {
                self.shared
                    .store
                    .create_with_agent(owner, key, fingerprint, session, agent)
                    .await
            }
            None => {
                self.shared
                    .store
                    .create(owner, key, fingerprint, session)
                    .await
            }
        }
        .map_err(store_error)?;
        Ok(id)
    }

    /// Check whether an owned session is still open.
    ///
    /// # Errors
    /// Reports a scope or persistence failure, not false absence.
    pub async fn exists(&self, owner: &Owner, session: &SessionId) -> Supervised<bool, S::Error> {
        self.shared.authorize(owner)?;
        self.shared
            .store
            .exists(owner, session)
            .await
            .map_err(store_error)
    }

    /// Reads the recorded kind of an open owned session.
    ///
    /// # Errors
    /// Reports a scope, unsupported-kind or persistence failure, not false absence.
    pub async fn session_kind(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> Supervised<Option<SessionKind>, S::Error> {
        self.shared.authorize(owner)?;
        self.shared
            .store
            .session_kind(owner, session)
            .await
            .map_err(store_error)
    }

    /// Reads the concrete agent id bound to an open owned agent session.
    ///
    /// # Errors
    /// Reports a scope, unsupported-kind or persistence failure, not false absence.
    pub async fn session_agent(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> Supervised<Option<String>, S::Error> {
        self.shared.authorize(owner)?;
        self.shared
            .store
            .session_agent(owner, session)
            .await
            .map_err(store_error)
    }

    /// Close an owned session without modifying unrelated work.
    ///
    /// # Errors
    /// Reports missing ownership, pending work, or persistence failure.
    pub async fn close(&self, owner: &Owner, session: &SessionId) -> Supervised<(), S::Error> {
        self.shared.authorize(owner)?;
        self.shared
            .store
            .close(owner, session)
            .await
            .map_err(store_error)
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
        self.shared
            .store
            .belongs_to_session(owner, id, session)
            .await
            .map_err(store_error)
    }
}
