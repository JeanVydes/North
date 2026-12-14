//! Bounded supervision and checked persistence for the composed runtime.

mod dispatcher;
mod execution;
mod observe;
#[cfg(test)]
mod tests;

use north_runtime::{
    Change, ExecutionId, Fingerprint, Owner, Prompt, RequestKey, SessionId, State, Store,
    StoreError, Submission,
};
use std::{
    collections::HashMap,
    num::NonZeroUsize,
    sync::{Arc, Mutex},
};
use thiserror::Error;
use tokio::{
    sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc, oneshot},
    task::{self, JoinError, JoinHandle},
};
use tokio_util::sync::CancellationToken;

use crate::{provider::Provider, store::SqliteStore};

#[derive(Debug, Error)]
pub(crate) enum SupervisionError {
    #[error("missing or invisible resource")]
    Missing,
    #[error("conflicting precondition")]
    Conflict,
    #[error("admission capacity exhausted")]
    Limit,
    #[error("state failed integrity checks")]
    Corrupt,
    #[error("the supervisor is closed")]
    Closed,
    #[error("the outcome is indeterminate")]
    Unknown,
    #[error("storage unavailable")]
    Store(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("supervised task failed")]
    Task(#[from] JoinError),
}

fn store_error<E: std::error::Error + Send + Sync + 'static>(
    source: StoreError<E>,
) -> SupervisionError {
    match source {
        StoreError::Missing => SupervisionError::Missing,
        StoreError::Conflict => SupervisionError::Conflict,
        StoreError::Limit => SupervisionError::Limit,
        StoreError::Corrupt => SupervisionError::Corrupt,
        StoreError::Backend(source) => SupervisionError::Store(Box::new(source)),
    }
}

type Supervised<T> = Result<T, SupervisionError>;

struct Shared {
    owner: Owner,
    store: SqliteStore,
    changed: Notify,
    active: Mutex<HashMap<ExecutionId, CancellationToken>>,
    capacity: Arc<Semaphore>,
}

impl Shared {
    async fn access<T>(
        self: &Arc<Self>,
        f: impl FnOnce(&SqliteStore) -> Result<T, StoreError<crate::store::Error>> + Send + 'static,
    ) -> Supervised<T>
    where
        T: Send + 'static,
    {
        let state = Arc::clone(self);
        task::spawn_blocking(move || f(&state.store))
            .await?
            .map_err(store_error)
    }

    fn authorize(&self, owner: &Owner) -> Supervised<()> {
        if owner == &self.owner {
            Ok(())
        } else {
            Err(SupervisionError::Missing)
        }
    }

    fn token(&self, id: &ExecutionId) -> Supervised<Option<CancellationToken>> {
        let active = self.active.lock().map_err(|_| SupervisionError::Unknown)?;
        Ok(active.get(id).cloned())
    }
}

struct Submit {
    owner: Owner,
    request: Submission,
    prompt: Prompt,
    lease: OwnedSemaphorePermit,
    reply: oneshot::Sender<Supervised<ExecutionId>>,
}

#[derive(Clone)]
pub(crate) struct Supervisor {
    shared: Arc<Shared>,
    inbox: mpsc::Sender<Submit>,
}

impl Supervisor {
    pub(crate) async fn start(
        store: SqliteStore,
        provider: Provider,
        owner: &Owner,
        capacity: NonZeroUsize,
        recovery_bound: NonZeroUsize,
        stop: CancellationToken,
    ) -> Supervised<(Self, JoinHandle<Supervised<()>>)> {
        let shared = Arc::new(Shared {
            owner: owner.clone(),
            store,
            changed: Notify::new(),
            active: Mutex::new(HashMap::new()),
            capacity: Arc::new(Semaphore::new(capacity.get())),
        });
        let owner = owner.clone();
        shared
            .access(move |store| north_runtime::recover(store, &owner, recovery_bound))
            .await?;
        let (inbox, reader) = mpsc::channel(capacity.get());
        let worker = tokio::spawn(dispatcher::drive(
            Arc::clone(&shared),
            Arc::new(provider),
            reader,
            stop,
        ));
        Ok((Self { shared, inbox }, worker))
    }

    pub(crate) async fn create(
        &self,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        session: &SessionId,
    ) -> Supervised<SessionId> {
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

    pub(crate) async fn exists(&self, owner: &Owner, session: &SessionId) -> Supervised<bool> {
        self.shared.authorize(owner)?;
        let (owner, session) = (owner.clone(), session.clone());
        self.shared
            .access(move |store| store.exists(&owner, &session))
            .await
    }

    pub(crate) async fn close(&self, owner: &Owner, session: &SessionId) -> Supervised<()> {
        self.shared.authorize(owner)?;
        let (owner, session) = (owner.clone(), session.clone());
        self.shared
            .access(move |store| store.close(&owner, &session))
            .await
    }

    pub(crate) async fn belongs_to_session(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        session: &SessionId,
    ) -> Supervised<bool> {
        self.shared.authorize(owner)?;
        let (owner, id, session) = (owner.clone(), id.clone(), session.clone());
        self.shared
            .access(move |store| store.belongs_to_session(&owner, &id, &session))
            .await
    }

    pub(crate) async fn submit(
        &self,
        owner: &Owner,
        request: Submission,
        prompt: Prompt,
    ) -> Supervised<ExecutionId> {
        self.shared.authorize(owner)?;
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
            prompt,
            lease,
            reply,
        };
        self.inbox.try_send(submit).map_err(|error| match error {
            mpsc::error::TrySendError::Closed(_) => SupervisionError::Closed,
            mpsc::error::TrySendError::Full(_) => SupervisionError::Limit,
        })?;
        receipt.await.map_err(|_| SupervisionError::Unknown)?
    }

    pub(crate) async fn cancel(&self, owner: &Owner, id: &ExecutionId) -> Supervised<()> {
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
