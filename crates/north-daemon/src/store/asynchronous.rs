//! Temporary bounded offload for the original blocking SQLite connection.
use super::{Database, Error, ResultOf, SqliteStore};
use north_runtime::{
    Admission, Change, Cursor, ExecutionId, Fingerprint, Observation, Owner, RequestKey, Revision,
    SessionId, Snapshot, Store, StoreError, Submission,
};
use std::{num::NonZeroUsize, sync::Arc};
use tokio::sync::Semaphore;

impl SqliteStore {
    async fn blocking<T: Send + 'static>(
        &self,
        lane: &Arc<Semaphore>,
        operation: impl FnOnce(&Database) -> ResultOf<T> + Send + 'static,
    ) -> ResultOf<T> {
        let permit = Arc::clone(lane)
            .acquire_owned()
            .await
            .map_err(|_| StoreError::Corrupt)?;
        let database = Arc::clone(&self.database);
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let result = operation(&database);
            drop(database);
            result
        })
        .await
        .map_err(|cause| StoreError::Backend(Error::Worker(cause)))?
    }
}

impl Store for SqliteStore {
    type Error = Error;
    async fn create(
        &self,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        session: &SessionId,
    ) -> ResultOf<SessionId> {
        let owner = owner.clone();
        let key = key.clone();
        let fingerprint = fingerprint.clone();
        let session = session.clone();
        self.blocking(&self.change, move |db| {
            db.create(&owner, &key, &fingerprint, &session)
        })
        .await
    }

    async fn exists(&self, owner: &Owner, session: &SessionId) -> ResultOf<bool> {
        let owner = owner.clone();
        let session = session.clone();
        self.blocking(&self.read, move |db| db.exists(&owner, &session))
            .await
    }

    async fn close(&self, owner: &Owner, session: &SessionId) -> ResultOf<()> {
        let owner = owner.clone();
        let session = session.clone();
        self.blocking(&self.change, move |db| db.close(&owner, &session))
            .await
    }

    async fn belongs_to_session(
        &self,
        owner: &Owner,
        execution: &ExecutionId,
        session: &SessionId,
    ) -> ResultOf<bool> {
        let owner = owner.clone();
        let execution = execution.clone();
        let session = session.clone();
        self.blocking(&self.read, move |db| {
            db.belongs_to_session(&owner, &execution, &session)
        })
        .await
    }

    async fn receipt(
        &self,
        owner: &Owner,
        submission: &Submission,
    ) -> ResultOf<Option<ExecutionId>> {
        let owner = owner.clone();
        let submission = submission.clone();
        self.blocking(&self.read, move |db| db.receipt(&owner, &submission))
            .await
    }

    async fn admit(&self, owner: &Owner, submission: &Submission) -> ResultOf<Admission> {
        let owner = owner.clone();
        let submission = submission.clone();
        self.blocking(&self.change, move |db| db.admit(&owner, &submission))
            .await
    }

    async fn snapshot(&self, owner: &Owner, execution: &ExecutionId) -> ResultOf<Snapshot> {
        let owner = owner.clone();
        let execution = execution.clone();
        self.blocking(&self.read, move |db| db.snapshot(&owner, &execution))
            .await
    }

    async fn change(
        &self,
        owner: &Owner,
        execution: &ExecutionId,
        revision: Revision,
        change: Change,
    ) -> ResultOf<Snapshot> {
        let owner = owner.clone();
        let execution = execution.clone();
        self.blocking(&self.change, move |db| {
            db.change(&owner, &execution, revision, change)
        })
        .await
    }

    async fn next(
        &self,
        owner: &Owner,
        execution: &ExecutionId,
        cursor: Cursor,
    ) -> ResultOf<Option<(Cursor, Observation)>> {
        let owner = owner.clone();
        let execution = execution.clone();
        self.blocking(&self.read, move |db| db.next(&owner, &execution, cursor))
            .await
    }

    async fn pending(
        &self,
        owner: &Owner,
        limit: NonZeroUsize,
    ) -> ResultOf<Vec<(ExecutionId, Snapshot)>> {
        let owner = owner.clone();
        self.blocking(&self.read, move |db| db.pending(&owner, limit))
            .await
    }
}

#[tokio::test]
async fn dropped_waiter_keeps_worker_capacity_and_database_lease()
-> Result<(), Box<dyn std::error::Error>> {
    use std::{
        future::{Future, poll_fn},
        sync::mpsc,
        task::Poll,
        time::Duration,
    };

    let temp = tempfile::tempdir()?;
    let path = temp.path().join("state");
    let store = SqliteStore::open(&path)?;
    let (release, wait) = mpsc::channel();
    let capacity = Arc::clone(&store.change);
    {
        let mut operation = std::pin::pin!(store.blocking(&capacity, move |_| {
            wait.recv_timeout(Duration::from_secs(3))
                .map_err(|_| StoreError::Corrupt)
        }));
        assert!(poll_fn(|cx| Poll::Ready(operation.as_mut().poll(cx).is_pending())).await);
    }
    assert_eq!(capacity.available_permits(), 0);
    drop(store);
    assert!(matches!(SqliteStore::open(&path), Err(Error::Lease(_))));
    release.send(())?;
    let permit = tokio::time::timeout(Duration::from_secs(2), capacity.acquire()).await??;
    drop(permit);
    let _again = SqliteStore::open(&path)?;
    Ok(())
}
