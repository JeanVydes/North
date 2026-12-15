//! A bounded, volatile North storage adapter.
mod codec;
mod result;
mod store;

const MAX_SESSIONS: usize = 128;
const MAX_EXECUTIONS: usize = 128;

use north_runtime::{
    Cursor, ExecutionId, Fingerprint, Observation, Owner, RequestKey, RetentionPolicy, SessionId,
    Snapshot, StoreError, Stored, Submission, UtcMillis,
};
use std::{
    convert::Infallible,
    sync::{Mutex, MutexGuard},
};

type ResultOf<T> = Stored<T, Infallible>;

/// Volatile Store instance. Receipts and observations survive until this
/// instance is dropped, never a process restart. One supervisor owns the
/// instance; hosts must exclude competing recovery and live mutation.
pub struct Memory {
    state: Mutex<Tables>,
}

impl Memory {
    /// Create a bounded volatile store with no sessions or executions.
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: Mutex::new(Tables::default()),
        }
    }
}

impl Default for Memory {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Default)]
struct Tables {
    sessions: Vec<Session>,
    executions: Vec<Record>,
    result_floor: Option<UtcMillis>,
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
    native_bytes: usize,
    native_count: usize,
    retention: Option<RetentionPolicy>,
    result: result::Slot,
}

fn lock<T>(value: &Mutex<T>) -> ResultOf<MutexGuard<'_, T>> {
    value.lock().map_err(|_| StoreError::Corrupt)
}

impl Memory {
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
            return if &e.fingerprint == request.fingerprint()
                && e.retention.as_ref() == request.retention()
            {
                Ok(Some(e.id.clone()))
            } else {
                Err(StoreError::Conflict)
            };
        }
        Ok(None)
    }
}
