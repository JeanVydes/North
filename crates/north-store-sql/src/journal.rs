//! Fenced protocol data, separate from host admission and observations.
mod data;
mod lease;
mod records;
mod retention;
mod sql;

use crate::RelationalStore;
use data::Session;
use raep_core::{Fingerprint, OperationKey};
use raep_ports::{
    BoxFuture, DurableAdmission, DurableSessionJournal, DurableStorageError as Error, JournalEntry,
    JournalRecovery, OperationReservation, OwnershipLease, PendingWork,
};
use raep_types::{InvocationOutcome, Response, SessionId};
use std::{fmt, time::SystemTime};

type Result<T> = std::result::Result<T, Error>;

fn invalid(reason: &str) -> Error {
    Error::Integrity(reason.to_owned())
}
fn unavailable<T>(_: T) -> Error {
    Error::Backend("protocol journal unavailable".to_owned())
}
fn now() -> Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(unavailable)?;
    i64::try_from(elapsed.as_millis()).map_err(unavailable)
}

#[derive(Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Namespace {
    principal: String,
    scope: String,
}

pub(super) struct Journal {
    namespace: Namespace,
    bound: bool,
    db: sea_orm::DatabaseConnection,
    epoch: Option<crate::owner::WriteEpoch>,
}
impl fmt::Debug for Journal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Journal")
    }
}

impl RelationalStore {
    /// Confirm or select protocol persistence before exposing the store to
    /// any consumer. A database that has admitted host sessions cannot switch
    /// between volatile and durable protocol state.
    ///
    /// # Errors
    ///
    /// Fails if the requested mode conflicts with retained data or cannot be verified.
    pub async fn verify_journal_mode(&self, enabled: bool) -> crate::ResultOf<()> {
        retention::verify_mode(self, enabled).await
    }

    /// Bind the protocol namespace to the configured runtime owner. This
    /// separates replay across principals and scopes, but does not authorize
    /// attachments: the host must still check the authenticated session.
    /// Share this store's pool and owner epoch with the official protocol journal.
    /// The database admits up to 32 live and 64 total resources across owners.
    /// Use with the one-MiB RAEP frame limit. Before returning Fresh the
    /// transaction charges for a maximal receipt and pending execution;
    /// this can limit concurrency below the item cap. Each resource retains at most
    /// 128 operations, 128 replay entries and independent 4 MiB encoded budgets
    /// for protocol state and replay. Only replay and expired terminal receipts
    /// can be evicted. A failed write rolls the entire projection back.
    /// Drain all users before the enclosing storage owner closes the pool. A lost
    /// acknowledgement never licenses a new effect; recover under a fresh fence.
    /// Compose once at startup before creating host sessions. Each fresh
    /// session reserves one durable slot in its domain transaction. A closed
    /// session keeps its slot for at least the default RAEP receipt retention
    /// interval. New allocations reclaim expired closed slots; open sessions
    /// are never evicted. The retained receipt supports settlement using the
    /// existing fence; a closed host session cannot attach after restart to
    /// recover a close acknowledgement lost before protocol settlement.
    ///
    /// # Errors
    ///
    /// Fails when the database has used volatile protocol state or the
    /// configured mode cannot be verified.
    pub async fn with_journal(
        mut self,
        owner: &north_runtime::Owner,
    ) -> crate::ResultOf<(Self, impl DurableSessionJournal + 'static)> {
        self.verify_journal_mode(true).await?;
        let mut port = self.journal(owner);
        port.bound = true;
        self.namespace = Some(port.namespace.clone());
        Ok((self, port))
    }

    pub(super) fn journal(&self, owner: &north_runtime::Owner) -> Journal {
        Journal {
            namespace: Namespace {
                principal: owner.principal().as_str().to_owned(),
                scope: owner.scope().as_str().to_owned(),
            },
            bound: false,
            db: self.db.clone(),
            epoch: self.epoch.clone(),
        }
    }
}

impl DurableSessionJournal for Journal {
    fn acquire<'a>(
        &'a self,
        resource: &'a str,
        owner: &'a str,
        ttl: i64,
    ) -> BoxFuture<'a, Result<OwnershipLease>> {
        Box::pin(async move {
            if resource.is_empty()
                || owner.is_empty()
                || resource.len() > 4096
                || owner.len() > 4096
                || ttl <= 0
            {
                return Err(invalid("invalid lease parameters"));
            }
            self.claim(resource, owner, ttl).await
        })
    }

    fn release<'a>(&'a self, lease: &'a OwnershipLease) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.surrender(lease))
    }

    fn recover<'a>(
        &'a self,
        id: &'a str,
        entries: usize,
        bytes: usize,
        operations: usize,
        token: u64,
    ) -> BoxFuture<'a, Result<JournalRecovery>> {
        Box::pin(async move {
            self.change(id, token, None, |state| {
                state.recover(entries, bytes, operations)
            })
            .await
        })
    }

    fn pending_work<'a>(
        &'a self,
        id: &'a str,
        max: usize,
        token: u64,
    ) -> BoxFuture<'a, Result<PendingWork>> {
        Box::pin(async move {
            self.change(id, token, None, |state| state.pending(max))
                .await
        })
    }

    fn append(&self, entry: JournalEntry, token: u64) -> BoxFuture<'_, Result<()>> {
        Box::pin(async move {
            let id = entry.session().clone();
            self.change(id.as_str(), token, None, |state| state.append(entry))
                .await
        })
    }

    fn append_and_settle_operation<'a>(
        &'a self,
        entry: JournalEntry,
        key: &'a OperationKey,
        fp: &'a Fingerprint,
        outcome: &'a Response,
        at: i64,
        token: u64,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let id = entry.session().clone();
            self.change(id.as_str(), token, None, |state| {
                entry.validate_operation(key)?;
                if matches!(
                    outcome,
                    Response::Accepted(_) | Response::Invoked(InvocationOutcome::Started(_))
                ) {
                    entry.validate_submission(key, outcome)?;
                }
                state.settle(key, fp, outcome, at)?;
                state.append(entry)
            })
            .await
        })
    }

    fn reserve_operation<'a>(
        &'a self,
        r: &'a OperationReservation,
        token: u64,
    ) -> BoxFuture<'a, Result<DurableAdmission>> {
        Box::pin(async move {
            self.change(
                r.session.as_str(),
                token,
                Some((&r.key, DurableAdmission::Conflict)),
                |state| state.reserve(r),
            )
            .await
        })
    }

    fn settle_operation<'a>(
        &'a self,
        id: &'a SessionId,
        key: &'a OperationKey,
        fp: &'a Fingerprint,
        outcome: &'a Response,
        at: i64,
        token: u64,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.change(id.as_str(), token, None, |state| {
                state.settle(key, fp, outcome, at)
            })
            .await
        })
    }

    fn mark_operation_indeterminate<'a>(
        &'a self,
        id: &'a SessionId,
        key: &'a OperationKey,
        fp: &'a Fingerprint,
        token: u64,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.change(id.as_str(), token, None, |state| state.interrupt(key, fp))
                .await
        })
    }

    fn remove<'a>(&'a self, id: &'a str, token: u64) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if self.bound {
                return Err(invalid("host-managed sessions retire through host close"));
            }
            self.change(id, token, None, |state| {
                state.retire();
                Ok(())
            })
            .await
        })
    }
}

impl Namespace {
    pub(super) async fn reserve_slot(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        owner: &north_runtime::Owner,
        session: &north_runtime::SessionId,
    ) -> crate::ResultOf<()> {
        use north_runtime::StoreError;
        if owner.principal().as_str() != self.principal || owner.scope().as_str() != self.scope {
            return Err(StoreError::Missing);
        }
        self.insert_slot(tx, session.as_str())
            .await
            .map_err(|error| match error {
                Error::Capacity { .. } => StoreError::Limit,
                Error::Integrity(_) => StoreError::Corrupt,
                _ => StoreError::Backend(crate::Error::Operation),
            })
    }

    async fn insert_slot(&self, tx: &sea_orm::DatabaseTransaction, resource: &str) -> Result<()> {
        retention::reclaim(tx).await?;
        let id = self.resource_id(resource)?;
        let mut state = Session::new(self, resource);
        state.header.fence = lease::allocate(tx, true).await?;
        let records = records::encode_session(state)?;
        sql::save(tx, &id, None, &records::Records::new(), &records).await
    }
}
