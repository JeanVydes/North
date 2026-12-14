//! Public store conformance with a model that has no durable backend.
#[path = "../../../tests/storage_contract/mod.rs"]
mod contract;
#[path = "storage/embedded.rs"]
mod embedded;

use std::{
    convert::Infallible,
    num::NonZeroUsize,
    sync::atomic::{AtomicBool, Ordering},
    sync::{Arc, Mutex, MutexGuard, mpsc},
};

use norte_core::{self as scenario_sdk, StreamEvent, Usage};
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

pub(crate) struct ReceiptBarrier {
    pub(crate) waiting: tokio::sync::Notify,
    pub(crate) release: Mutex<mpsc::Receiver<()>>,
}

impl ReceiptBarrier {
    fn pause(&self) -> ResultOf<()> {
        self.waiting.notify_one();
        lock(&self.release)?
            .recv_timeout(std::time::Duration::from_secs(3))
            .map_err(|_| StoreError::Corrupt)
    }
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

    fn read<T>(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        read: impl FnOnce(&Record) -> ResultOf<T>,
    ) -> ResultOf<T> {
        let state = lock(&self.state)?;
        read(
            state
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

impl Store for Memory {
    type Error = Infallible;

    fn create(
        &self,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        session: &SessionId,
    ) -> ResultOf<SessionId> {
        let mut state = lock(&self.state)?;
        let sessions = &mut state.sessions;
        if let Some(s) = sessions.iter().find(|s| &s.owner == owner && &s.key == key) {
            return if s.open && &s.fingerprint == fingerprint {
                Ok(s.id.clone())
            } else {
                Err(StoreError::Conflict)
            };
        }
        if sessions
            .iter()
            .any(|s| &s.owner == owner && &s.id == session)
        {
            return Err(StoreError::Conflict);
        }
        sessions.push(Session {
            owner: owner.clone(),
            key: key.clone(),
            fingerprint: fingerprint.clone(),
            id: session.clone(),
            open: true,
        });
        Ok(session.clone())
    }
    fn exists(&self, owner: &Owner, session: &SessionId) -> ResultOf<bool> {
        Ok(lock(&self.state)?.contains(owner, session))
    }
    fn close(&self, owner: &Owner, session: &SessionId) -> ResultOf<()> {
        let mut state = lock(&self.state)?;
        if state.executions.iter().any(|e| {
            &e.owner == owner
                && e.session.as_ref() == Some(session)
                && !matches!(e.value.state(), State::Terminal(_))
        }) {
            return Err(StoreError::Conflict);
        }
        let s = state
            .sessions
            .iter_mut()
            .find(|s| &s.owner == owner && &s.id == session)
            .ok_or(StoreError::Missing)?;
        s.open = false;
        Ok(())
    }
    fn belongs_to_session(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        session: &SessionId,
    ) -> ResultOf<bool> {
        let state = lock(&self.state)?;
        Ok(state.contains(owner, session)
            && state
                .executions
                .iter()
                .any(|e| &e.owner == owner && &e.id == id && e.session.as_ref() == Some(session)))
    }
    fn receipt(&self, owner: &Owner, request: &Submission) -> ResultOf<Option<ExecutionId>> {
        lock(&self.state)?.receipt(owner, request)
    }
    fn admit(&self, owner: &Owner, request: &Submission) -> ResultOf<Admission> {
        let mut state = lock(&self.state)?;
        if let Some(id) = state.receipt(owner, request)? {
            return Ok(Admission::Replay(id));
        }
        let entries = &mut state.executions;
        if entries
            .iter()
            .any(|e| &e.owner == owner && &e.id == request.execution())
        {
            return Err(StoreError::Conflict);
        }
        entries.push(Record {
            owner: owner.clone(),
            id: request.execution().clone(),
            session: request.session().cloned(),
            key: request.key().clone(),
            fingerprint: request.fingerprint().clone(),
            value: Snapshot::admitted(),
            events: Vec::new(),
        });
        drop(state);
        if let Some(wait) = &self.after_commit {
            wait.pause()?;
        }
        Ok(Admission::Fresh(request.execution().clone()))
    }
    fn snapshot(&self, owner: &Owner, id: &ExecutionId) -> ResultOf<Snapshot> {
        self.read(owner, id, |e| Ok(e.value.clone()))
    }
    fn change(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        expected: Revision,
        change: Change,
    ) -> ResultOf<Snapshot> {
        if change == Change::Start && self.reject_start.load(Ordering::SeqCst) {
            return Err(StoreError::Conflict);
        }
        let mut state = lock(&self.state)?;
        let records = &mut state.executions;
        let e = records
            .iter_mut()
            .find(|e| &e.owner == owner && &e.id == id)
            .ok_or(StoreError::Missing)?;
        if e.value.revision() != expected {
            return Err(StoreError::Conflict);
        }
        let cancelling = change == Change::Cancel;
        let (next, event) = e.value.advance(change).map_err(|_| StoreError::Conflict)?;
        if let Some(event) = event {
            e.events.push((next.cursor(), event));
        }
        e.value = next.clone();
        drop(state);
        if cancelling && let Some(wait) = &self.after_cancel {
            wait.pause()?;
        }
        Ok(next)
    }
    fn next(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        after: Cursor,
    ) -> ResultOf<Option<(Cursor, Observation)>> {
        self.read(owner, id, |e| {
            if after > e.value.cursor() {
                return Err(StoreError::Conflict);
            }
            Ok(e.events.iter().find(|(cursor, _)| *cursor > after).cloned())
        })
    }
    fn pending(
        &self,
        owner: &Owner,
        bound: NonZeroUsize,
    ) -> ResultOf<Vec<(ExecutionId, Snapshot)>> {
        let mut pending = Vec::new();
        for e in lock(&self.state)?
            .executions
            .iter()
            .filter(|e| &e.owner == owner && !matches!(e.value.state(), State::Terminal(_)))
        {
            if pending.len() >= bound.get() {
                return Err(StoreError::Limit);
            }
            pending.push((e.id.clone(), e.value.clone()));
        }
        Ok(pending)
    }
}

#[test]
fn contract_holds_without_durable_storage() -> Result<(), Box<dyn std::error::Error>> {
    contract::assert_store_contract(&Memory::default())
}
