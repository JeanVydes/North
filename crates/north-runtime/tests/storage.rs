//! Public store conformance with a model that has no durable backend.
#[path = "storage/barrier.rs"]
mod barrier;
#[path = "../../../tests/storage_contract/mod.rs"]
mod contract;
#[path = "storage/fixture.rs"]
mod fixture;
use barrier::ReceiptBarrier;
#[path = "storage/embedded.rs"]
mod embedded;
use std::{
    convert::Infallible,
    num::NonZeroUsize,
    sync::atomic::{AtomicBool, Ordering},
    sync::{Arc, Mutex, MutexGuard},
};

use norte_core as scenario_sdk;
use north_runtime::{
    Admission, Change, Cursor, ExecutionId, Fingerprint, Observation, Owner, RequestKey, Revision,
    SessionId, Snapshot, State, Store, StoreError, Stored, Submission,
};

type ResultOf<T> = Stored<T, Infallible>;

#[derive(Clone, Default)]
pub(crate) struct Memory {
    state: Arc<Mutex<Tables>>,
    reject_start: Arc<AtomicBool>,
    after_commit: Option<Arc<ReceiptBarrier>>,
    after_cancel: Option<Arc<ReceiptBarrier>>,
    before_result: Option<Arc<ReceiptBarrier>>,
    result_rejection: Option<ResultRejection>,
}

#[derive(Clone, Copy)]
enum ResultRejection {
    Capacity,
    OtherLimit,
}

#[derive(Default)]
struct Tables {
    sessions: Vec<Session>,
    executions: Vec<Record>,
}

struct Session {
    owner: Owner,
    id: SessionId,
    key: RequestKey,
    fingerprint: Fingerprint,
    open: bool,
}

struct Record {
    owner: Owner,
    id: ExecutionId,
    session: Option<SessionId>,
    key: RequestKey,
    fingerprint: Fingerprint,
    value: Snapshot,
    events: Vec<(Cursor, Observation)>,
}

fn lock<T>(value: &Mutex<T>) -> ResultOf<MutexGuard<'_, T>> {
    value.lock().map_err(|_| StoreError::Corrupt)
}

impl Memory {
    pub(crate) fn reject_start(&self) {
        self.reject_start.store(true, Ordering::SeqCst);
    }

    pub(crate) fn pause_admission(after_commit: Arc<ReceiptBarrier>) -> Self {
        Self {
            after_commit: Some(after_commit),
            ..Self::default()
        }
    }

    pub(crate) fn pause_cancel(after_cancel: Arc<ReceiptBarrier>) -> Self {
        Self {
            after_cancel: Some(after_cancel),
            ..Self::default()
        }
    }

    pub(crate) fn pause_result(before_result: Arc<ReceiptBarrier>) -> Self {
        Self {
            before_result: Some(before_result),
            ..Self::default()
        }
    }

    fn reject_retained_result(result_rejection: ResultRejection) -> Self {
        Self {
            result_rejection: Some(result_rejection),
            ..Self::default()
        }
    }

    fn read<T>(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        read: impl FnOnce(&Record) -> ResultOf<T>,
    ) -> ResultOf<T> {
        read(
            lock(&self.state)?
                .executions
                .iter()
                .find(|e| &e.owner == owner && &e.id == id)
                .ok_or(StoreError::Missing)?,
        )
    }
}

impl Tables {
    fn contains(&self, owner: &Owner, session: &SessionId) -> bool {
        self.sessions
            .iter()
            .any(|s| &s.owner == owner && &s.id == session && s.open)
    }

    fn receipt(&self, owner: &Owner, request: &Submission) -> ResultOf<Option<ExecutionId>> {
        if let Some(session) = request.session()
            && !self.contains(owner, session)
        {
            return Err(StoreError::Missing);
        }
        if let Some(e) = self.executions.iter().find(|e| {
            &e.owner == owner && e.session.as_ref() == request.session() && &e.key == request.key()
        }) {
            return if &e.fingerprint == request.fingerprint() {
                Ok(Some(e.id.clone()))
            } else {
                Err(StoreError::Conflict)
            };
        }
        Ok(None)
    }
}

#[tokio::test]
async fn contract_holds_without_durable_storage() -> Result<(), Box<dyn std::error::Error>> {
    contract::assert_store_contract(&Memory::default()).await
}
