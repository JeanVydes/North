//! Bounded supervision over host-owned persistence and Norte SDK inference.

mod active;
mod behavior;
mod binding;
mod cancellation;
mod dispatcher;
mod epoch;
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
pub use epoch::GenerationPolicy;
pub use errors::SupervisionError;
pub use failure::{FailureCategory, GenerationFailure, GenerationOutcome, StreamOutcome};
pub use inference::{Inference, ParentScope, generate_supervised};
pub use observe::ObservationReader;
pub use retained::{BehaviorRequest, RetainedReader};
pub use stream::{SupervisedStream, generate_supervised_stream};

use crate::{
    Admission, ExecutionId, Fingerprint, Owner, RequestKey, SessionAgentBinding, SessionId,
    SessionKind, Store, Submission,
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
    epoch: Option<Arc<epoch::GenerationCoordinator>>,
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
    /// # Errors
    /// Reports inadmissible capacity or failure to reconcile the scope.
    pub async fn start(
        store: S,
        owner: &Owner,
        capacity: NonZeroUsize,
        recovery_bound: NonZeroUsize,
        stop: CancellationToken,
    ) -> Supervised<(Self, JoinHandle<Supervised<(), S::Error>>), S::Error> {
        Self::start_with_policy(store, owner, capacity, recovery_bound, None, stop).await
    }

    /// Reconcile bounded work and start a dispatch owner with optional generation policy.
    ///
    /// # Errors
    /// Reports unsupported generation policy, inadmissible capacity, or recovery failures.
    pub async fn start_with_policy(
        store: S,
        owner: &Owner,
        capacity: NonZeroUsize,
        recovery_bound: NonZeroUsize,
        policy: Option<GenerationPolicy>,
        stop: CancellationToken,
    ) -> Supervised<(Self, JoinHandle<Supervised<(), S::Error>>), S::Error> {
        if capacity.get() > Semaphore::MAX_PERMITS {
            return Err(SupervisionError::Limit);
        }
        if policy.is_some() && !store.supports_generations() {
            return Err(SupervisionError::Unsupported);
        }
        crate::recover(&store, owner, recovery_bound)
            .await
            .map_err(store_error)?;
        let epoch = match policy {
            Some(policy) => {
                let watermarks = store
                    .generation_watermarks(owner)
                    .await
                    .map_err(store_error)?;
                Some(epoch::GenerationCoordinator::new(policy, watermarks))
            }
            None => None,
        };
        let shared = Arc::new(Shared {
            owner: owner.clone(),
            store,
            active: Mutex::new(HashMap::new()),
            capacity: Arc::new(Semaphore::new(capacity.get())),
            behaviors: Arc::new(Semaphore::new(capacity.get())),
            cancellations: cancellation::CancellationTasks::new(capacity, stop.clone()),
            epoch,
        });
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
        policy: Option<&SessionAgentBinding>,
    ) -> Supervised<SessionId, S::Error> {
        self.shared.authorize(owner)?;
        if let Some(coordinator) = &self.shared.epoch {
            return coordinator
                .create_session(&self.shared.store, owner, key, fingerprint, session, policy)
                .await;
        }
        let id = match policy {
            Some(policy) => {
                self.shared
                    .store
                    .create_with_policy(owner, key, fingerprint, session, policy)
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

    /// Reads the agent-selection policy bound to an open owned session.
    ///
    /// # Errors
    /// Reports a scope, unsupported-kind or persistence failure, not false absence.
    pub async fn session_agent_policy(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> Supervised<Option<SessionAgentBinding>, S::Error> {
        self.shared.authorize(owner)?;
        self.shared
            .store
            .session_agent_policy(owner, session)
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
            .map_err(store_error)?;
        if let Some(coordinator) = &self.shared.epoch {
            coordinator.on_session_closed(session);
            let _ = coordinator
                .reclaim_eligible(&self.shared.store, owner, Some(session))
                .await;
        }
        Ok(())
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
