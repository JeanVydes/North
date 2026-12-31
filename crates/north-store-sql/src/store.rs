use std::num::NonZeroUsize;

use north_runtime::{
    Admission, Change, Cursor, ExecutionId, Fingerprint, Observation, Owner, RequestKey, Revision,
    SessionAgentBinding, SessionId, SessionKind, Snapshot, Store, Submission,
};
use sea_orm::{ConnectionTrait, DatabaseConnection};

use crate::{
    Error, ResultOf, admission, bound, consistent_read, database, identity, observe, owner_keys,
    records, session,
};

/// Relational implementation of North's asynchronous storage contract.
///
/// Opening a production store requires a verified bootstrap and recovery lease.
/// This type intentionally exposes no public constructor yet.
pub struct RelationalStore {
    pub(super) db: DatabaseConnection,
    pub(super) epoch: Option<crate::owner::WriteEpoch>,
}

impl Store for RelationalStore {
    type Error = Error;

    async fn create(
        &self,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        id: &SessionId,
    ) -> ResultOf<SessionId> {
        session::create(
            &self.db,
            self.epoch.as_ref(),
            owner,
            key,
            fingerprint,
            id,
            None,
        )
        .await
    }

    async fn create_with_policy(
        &self,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        id: &SessionId,
        policy: &SessionAgentBinding,
    ) -> ResultOf<SessionId> {
        session::create(
            &self.db,
            self.epoch.as_ref(),
            owner,
            key,
            fingerprint,
            id,
            Some(policy),
        )
        .await
    }

    async fn exists(&self, owner: &Owner, id: &SessionId) -> ResultOf<bool> {
        let tx = consistent_read(&self.db).await?;
        let open = session::session_open(&tx, owner, id, session::SessionCheck::Read).await?;
        tx.commit().await.map_err(database)?;
        Ok(open == Some(true))
    }

    async fn session_kind(&self, owner: &Owner, id: &SessionId) -> ResultOf<Option<SessionKind>> {
        session::session_kind(&self.db, owner, id).await
    }

    async fn session_agent_policy(
        &self,
        owner: &Owner,
        id: &SessionId,
    ) -> ResultOf<Option<SessionAgentBinding>> {
        session::session_agent_policy(&self.db, owner, id).await
    }

    async fn close(&self, owner: &Owner, id: &SessionId) -> ResultOf<()> {
        session::close(&self.db, self.epoch.as_ref(), owner, id).await
    }

    async fn belongs_to_session(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        session: &SessionId,
    ) -> ResultOf<bool> {
        let tx = consistent_read(&self.db).await?;
        let query = bound(
            tx.get_database_backend(),
            "SELECT 1 AS found FROM executions e JOIN sessions s ON s.principal=e.principal AND s.scope=e.scope AND s.session=e.session
             WHERE e.principal=? AND e.scope=? AND e.execution=? AND e.session=? AND s.closed=?",
            owner_keys(owner).into_iter().chain([identity(id.as_str()), identity(session.as_str()), false.into()]),
        )?;
        let found = tx.query_one_raw(query).await.map_err(database)?.is_some();
        tx.commit().await.map_err(database)?;
        Ok(found)
    }

    async fn receipt(
        &self,
        owner: &Owner,
        submission: &Submission,
    ) -> ResultOf<Option<ExecutionId>> {
        if submission.retention().is_some() {
            return Err(north_runtime::StoreError::Unsupported);
        }
        admission::receipt(&self.db, owner, submission).await
    }

    async fn admit(&self, owner: &Owner, submission: &Submission) -> ResultOf<Admission> {
        if submission.retention().is_some() {
            return Err(north_runtime::StoreError::Unsupported);
        }
        admission::admit(&self.db, self.epoch.as_ref(), owner, submission).await
    }

    async fn snapshot(&self, owner: &Owner, id: &ExecutionId) -> ResultOf<Snapshot> {
        records::snapshot(&self.db, owner, id).await
    }

    async fn change(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        expected: Revision,
        change: Change<'_>,
    ) -> ResultOf<Snapshot> {
        if matches!(change, Change::CompleteRetained(_)) {
            return Err(north_runtime::StoreError::Unsupported);
        }
        records::change(&self.db, self.epoch.as_ref(), owner, id, expected, change).await
    }

    async fn request_cancel(&self, owner: &Owner, id: &ExecutionId) -> ResultOf<Snapshot> {
        records::request_cancel(&self.db, self.epoch.as_ref(), owner, id).await
    }

    async fn next(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        after: Cursor,
    ) -> ResultOf<Option<(Cursor, Observation)>> {
        observe::next(&self.db, owner, id, after).await
    }

    async fn pending(
        &self,
        owner: &Owner,
        bound: NonZeroUsize,
    ) -> ResultOf<Vec<(ExecutionId, Snapshot)>> {
        records::pending(&self.db, self.epoch.as_ref(), owner, bound).await
    }
}
