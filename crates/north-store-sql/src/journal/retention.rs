//! Close keeps the current protocol fence available for RAEP settlement.
//! Reclaim only after the closed session's retention deadline.
use super::{
    Namespace, Result, invalid, lease, now,
    records::Id,
    sql::{bytes, load, one, query},
    unavailable,
};
use north_runtime::{Owner, PrincipalId, ScopeId, SessionId, StoreError};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseTransaction};

const RETENTION_MILLIS: i64 = 86_400_000;

impl Namespace {
    pub(super) fn host(&self, resource: &str) -> Result<(Owner, SessionId)> {
        let principal = PrincipalId::new(self.principal.clone()).map_err(unavailable)?;
        let scope = ScopeId::new(self.scope.clone()).map_err(unavailable)?;
        Ok((
            Owner::new(principal, scope),
            SessionId::new(resource).map_err(unavailable)?,
        ))
    }

    fn retention_deadline(at: i64) -> Result<i64> {
        at.checked_add(RETENTION_MILLIS)
            .ok_or_else(|| invalid("retention deadline overflow"))
    }

    pub(crate) async fn close_slot(
        &self,
        tx: &DatabaseTransaction,
        owner: &Owner,
        session: &SessionId,
    ) -> crate::ResultOf<()> {
        if owner.principal().as_str() != self.principal || owner.scope().as_str() != self.scope {
            return Err(StoreError::Missing);
        }
        let id = self
            .resource_id(session.as_str())
            .map_err(|_| StoreError::Corrupt)?;
        let (_, records) = load(tx, &id).await.map_err(|_| StoreError::Corrupt)?;
        let session = super::records::decode(self, session.as_str(), &records)
            .map_err(|_| StoreError::Corrupt)?;
        let mut unfinished = session
            .operations
            .values()
            .filter(|operation| operation.unresolved());
        if !session.runs.is_empty()
            || unfinished
                .next()
                .is_some_and(|operation| !operation.close_admission())
            || unfinished.next().is_some()
        {
            return Err(StoreError::Conflict);
        }
        let expiry = session
            .header
            .lease
            .map_or(0, |lease| lease.expires_at_millis);
        let deadline = now()
            .and_then(|at| Self::retention_deadline(at.max(expiry)))
            .map_err(|_| StoreError::Corrupt)?;
        one(
            tx,
            "UPDATE raep_sessions SET retire_after=? WHERE resource=? AND retire_after IS NULL",
            [deadline.into(), bytes(&id)],
        )
        .await
        .map_err(|_| StoreError::Corrupt)?;
        one(
            tx,
            "UPDATE raep_capacity SET retained=retained+1 WHERE singleton=1 AND retained<occupied",
            [],
        )
        .await
        .map_err(|_| StoreError::Corrupt)
    }
}

pub(super) async fn reclaim(tx: &DatabaseTransaction) -> Result<()> {
    let sql = if tx.get_database_backend() == DatabaseBackend::Sqlite {
        "SELECT resource,revision FROM raep_sessions WHERE retire_after<=? ORDER BY resource LIMIT 64"
    } else {
        "SELECT resource,revision FROM raep_sessions WHERE retire_after<=? ORDER BY resource LIMIT 64 FOR UPDATE"
    };
    let rows = tx
        .query_all_raw(query(tx, sql, [now()?.into()])?)
        .await
        .map_err(unavailable)?;
    for row in rows {
        let raw: Vec<u8> = row.try_get("", "resource").map_err(unavailable)?;
        let id: Id = raw
            .try_into()
            .map_err(|_| invalid("invalid resource key"))?;
        let revision = row.try_get("", "revision").map_err(unavailable)?;
        lease::retire(tx, &id, revision, true).await?;
    }
    Ok(())
}

pub(super) async fn verify_mode(
    store: &crate::RelationalStore,
    enabled: bool,
) -> crate::ResultOf<()> {
    use crate::{bound, database, mutation};
    let tx = mutation(&store.db, store.epoch.as_ref()).await?;
    let backend = tx.get_database_backend();
    let expected = i64::from(enabled);
    let _ = tx.execute_raw(bound(
        backend,
        "UPDATE raep_capacity SET durable=? WHERE singleton=1 AND NOT EXISTS (SELECT 1 FROM sessions LIMIT 1)",
        [expected.into()],
    )?).await.map_err(database)?;
    let row = tx
        .query_one_raw(bound(
            backend,
            "SELECT durable FROM raep_capacity WHERE singleton=1",
            [],
        )?)
        .await
        .map_err(database)?
        .ok_or(StoreError::Corrupt)?;
    if row.try_get::<i64>("", "durable").map_err(database)? != expected {
        return Err(StoreError::Conflict);
    }
    tx.commit().await.map_err(database)
}
