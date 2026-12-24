//! A bounded, volatile North storage adapter.
mod codec;
mod result;
mod session;
mod store;
pub use result::ResultLimits;

pub(crate) const MAX_SESSIONS: usize = 128;
const MAX_EXECUTIONS: usize = 128;

use north_runtime::{
    Change, Cursor, ExecutionId, Fingerprint, Observation, Owner, RequestKey, SessionId, Snapshot,
    State, StoreError, Stored, Submission,
};
use std::{
    convert::Infallible,
    sync::{Mutex, MutexGuard},
};

type ResultOf<T> = Stored<T, Infallible>;

/// Volatile Store instance. Receipts and observations survive until this
/// instance is dropped, never a process restart. One supervisor owns the
/// instance; hosts must exclude competing recovery and live mutation.
///
/// Open-session and sessionless execution records are never evicted. Once the
/// execution table reaches its bound, the oldest terminal record belonging to
/// a closed session may be reclaimed to admit new work.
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
    result_limits: Option<ResultLimits>,
}

pub(crate) struct Session {
    pub(crate) owner: Owner,
    pub(crate) id: SessionId,
    pub(crate) key: RequestKey,
    pub(crate) fingerprint: Fingerprint,
    pub(crate) open: bool,
    pub(crate) agent: Option<String>,
}

struct Record {
    owner: Owner,
    id: ExecutionId,
    session: Option<SessionId>,
    key: RequestKey,
    fingerprint: Fingerprint,
    value: Snapshot,
    retention: Option<north_runtime::RetentionPolicy>,
    output: result::Slot,
    events: Vec<(Cursor, Observation)>,
    native_bytes: usize,
    native_count: usize,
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

    fn reclaim_closed_terminal(&mut self) -> bool {
        let Some(index) = self.executions.iter().position(|e| {
            e.session
                .as_ref()
                .is_some_and(|sid| !self.contains(&e.owner, sid))
                && matches!(e.value.state(), State::Terminal(_))
        }) else {
            return false;
        };
        self.executions.remove(index);
        true
    }

    fn receipt(&self, owner: &Owner, request: &Submission) -> ResultOf<Option<ExecutionId>> {
        if let Some(session) = request.session()
            && !self.contains(owner, session)
        {
            return Err(StoreError::Missing);
        }
        if request.retention().is_some() && self.result_limits.is_none() {
            return Err(StoreError::Unsupported);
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

impl Memory {
    fn update<'a>(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        decide: impl FnOnce(&Snapshot) -> ResultOf<Option<Change<'a>>>,
    ) -> ResultOf<Snapshot> {
        let mut state = lock(&self.state)?;
        let e = state
            .executions
            .iter_mut()
            .find(|e| &e.owner == owner && &e.id == id)
            .ok_or(StoreError::Missing)?;
        let Some(change) = decide(&e.value)? else {
            return Ok(e.value.clone());
        };
        if matches!(
            change,
            Change::Observe(_) | Change::Settle(north_runtime::Outcome::Completed)
        ) && e.retention.is_some()
        {
            return Err(StoreError::Conflict);
        }
        let (change, bytes, count) = codec::prepare(e, change)?;
        let (next, event) = e.value.advance(change).map_err(|_| StoreError::Conflict)?;
        if let Some(event) = event {
            e.events.push((next.cursor(), event));
        }
        if matches!(next.state(), State::Terminal(_)) {
            e.output = result::Slot::Vacant;
        }
        e.value = next.clone();
        e.native_bytes = bytes;
        e.native_count = count;
        Ok(next)
    }
}

#[cfg(test)]
mod tests;
