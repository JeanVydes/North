//! Isolated binding to the official asynchronous RAEP storage port.
//! Own a bounded blocking slot even if the caller drops its result future.

use super::{Journal, ResultOf, events, receipts, session};
use raep_core::{Fingerprint, OperationKey};
use raep_ports::{
    BoxFuture, DurableAdmission, DurableSessionJournal, DurableStorageError, JournalEntry,
    JournalRecovery, OperationIntent, OperationReservation, OwnershipLease, PendingWork,
};
use raep_types::{Response, SessionId};
use std::{fmt, sync::Arc};
use tokio::sync::Semaphore;

mod challenge;
#[cfg(target_os = "linux")]
mod in_flight;
#[cfg(target_os = "linux")]
mod pre_admit;
mod restart;

const BLOCKING_SLOTS: usize = 8;

struct FixturePort {
    journal: Arc<Journal>,
    slots: Arc<Semaphore>,
}

impl fmt::Debug for FixturePort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FixturePort").finish_non_exhaustive()
    }
}

impl FixturePort {
    fn new(journal: Journal) -> Self {
        Self {
            journal: Arc::new(journal),
            slots: Arc::new(Semaphore::new(BLOCKING_SLOTS)),
        }
    }

    async fn work<T: Send + 'static>(
        &self,
        action: impl FnOnce(&Journal) -> ResultOf<T> + Send + 'static,
    ) -> ResultOf<T> {
        let slot = Arc::clone(&self.slots).try_acquire_owned().map_err(|_| {
            DurableStorageError::Capacity {
                max: BLOCKING_SLOTS,
            }
        })?;
        let journal = Arc::clone(&self.journal);
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            action(&journal)
        })
        .await
        .map_err(|_| DurableStorageError::Backend("journal worker failed".into()))?
    }
}

impl DurableSessionJournal for FixturePort {
    fn acquire<'a>(
        &'a self,
        resource: &'a str,
        owner: &'a str,
        ttl_millis: i64,
    ) -> BoxFuture<'a, ResultOf<OwnershipLease>> {
        Box::pin(async move {
            let id = session(resource)?;
            if owner.is_empty() || owner.len() > 512 {
                return Err(super::invalid("invalid lease holder"));
            }
            let owner = owner.to_owned();
            self.work(move |journal| journal.acquire(id.as_str(), &owner, ttl_millis))
                .await
        })
    }

    fn release<'a>(&'a self, lease: &'a OwnershipLease) -> BoxFuture<'a, ResultOf<()>> {
        Box::pin(async move {
            session(&lease.resource)?;
            if lease.owner.is_empty() || lease.owner.len() > 512 {
                return Err(super::invalid("invalid lease holder"));
            }
            let lease = lease.clone();
            self.work(move |journal| journal.release(&lease)).await
        })
    }

    fn recover<'a>(
        &'a self,
        resource: &'a str,
        max_entries: usize,
        max_bytes: usize,
        max_operations: usize,
        token: u64,
    ) -> BoxFuture<'a, ResultOf<JournalRecovery>> {
        Box::pin(async move {
            let id = session(resource)?;
            self.work(move |journal| {
                journal.recover_fixture(id.as_str(), max_entries, max_bytes, max_operations, token)
            })
            .await
        })
    }

    fn pending_work<'a>(
        &'a self,
        resource: &'a str,
        max: usize,
        token: u64,
    ) -> BoxFuture<'a, ResultOf<PendingWork>> {
        Box::pin(async move {
            let id = session(resource)?;
            self.work(move |journal| {
                journal.fenced(&id, token, |tx| {
                    let key = journal.key(&id);
                    Ok(PendingWork {
                        executions: events::pending::list(tx, key, max)?,
                        submissions: receipts::prepared(tx, key, max)?,
                    })
                })
            })
            .await
        })
    }

    fn append(&self, entry: JournalEntry, token: u64) -> BoxFuture<'_, ResultOf<()>> {
        Box::pin(async move {
            self.work(move |journal| journal.append(&entry, token, events::Retention::FULL))
                .await
        })
    }

    fn append_and_settle_operation<'a>(
        &'a self,
        entry: JournalEntry,
        key: &'a OperationKey,
        fingerprint: &'a Fingerprint,
        outcome: &'a Response,
        at: i64,
        token: u64,
    ) -> BoxFuture<'a, ResultOf<()>> {
        Box::pin(async move {
            let key = key.clone();
            let fp = fingerprint.clone();
            drop(super::codec::encode_record(outcome)?);
            let outcome = outcome.clone();
            self.work(move |journal| {
                journal.append_and_settle_operation(&entry, &key, &fp, &outcome, at, token)
            })
            .await
        })
    }

    fn reserve_operation<'a>(
        &'a self,
        reservation: &'a OperationReservation,
        token: u64,
    ) -> BoxFuture<'a, ResultOf<DurableAdmission>> {
        Box::pin(async move {
            bound_reservation(reservation)?;
            let reservation = reservation.clone();
            self.work(move |journal| journal.reserve_operation(&reservation, token))
                .await
        })
    }

    fn settle_operation<'a>(
        &'a self,
        session: &'a SessionId,
        key: &'a OperationKey,
        fingerprint: &'a Fingerprint,
        outcome: &'a Response,
        at: i64,
        token: u64,
    ) -> BoxFuture<'a, ResultOf<()>> {
        Box::pin(async move {
            let session = session.clone();
            let key = key.clone();
            let fp = fingerprint.clone();
            drop(super::codec::encode_record(outcome)?);
            let outcome = outcome.clone();
            self.work(move |journal| {
                journal.settle_operation(&session, &key, &fp, &outcome, at, token)
            })
            .await
        })
    }

    fn mark_operation_indeterminate<'a>(
        &'a self,
        session: &'a SessionId,
        key: &'a OperationKey,
        fingerprint: &'a Fingerprint,
        token: u64,
    ) -> BoxFuture<'a, ResultOf<()>> {
        Box::pin(async move {
            let session = session.clone();
            let key = key.clone();
            let fp = fingerprint.clone();
            self.work(move |journal| {
                journal.mark_operation_indeterminate(&session, &key, &fp, token)
            })
            .await
        })
    }

    fn remove<'a>(&'a self, resource: &'a str, token: u64) -> BoxFuture<'a, ResultOf<()>> {
        Box::pin(async move {
            let id = session(resource)?;
            self.work(move |journal| journal.remove(id.as_str(), token))
                .await
        })
    }
}

// The port borrows inputs. Bound typed cloning before delegating SQLite to
// the blocking worker. The owning transaction still validates the record.
fn bound_reservation(value: &OperationReservation) -> ResultOf<()> {
    use super::codec::encode_record;
    drop(encode_record(&value.key)?);
    match &value.intent {
        OperationIntent::Command => {}
        OperationIntent::Submission { input, negotiated } => {
            drop(encode_record(&(input, negotiated))?);
        }
        OperationIntent::Invocation { contract } => drop(encode_record(contract)?),
        OperationIntent::RespondInteraction {
            interaction,
            answer,
        } => {
            drop(encode_record(&(interaction, answer))?);
        }
    }
    Ok(())
}

#[tokio::test]
async fn pinned_storage_port_conformance() -> Result<(), Box<dyn std::error::Error>> {
    use north_runtime::{Owner, PrincipalId, ScopeId};
    let temp = tempfile::tempdir()?;
    let owner = Owner::new(PrincipalId::new("suite-owner")?, ScopeId::new("suite")?);
    let port = FixturePort::new(Journal::open(&temp.path().join("fixture"), owner)?);
    tokio::time::timeout(
        std::time::Duration::from_secs(20),
        raep_conformance::storage::run_storage_conformance(&port, "north"),
    )
    .await??;
    Ok(())
}
