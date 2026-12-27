//! A bounded, volatile North storage adapter.
mod codec;
mod reclaim;
mod result;
mod session;
mod store;
pub use result::ResultLimits;

pub(crate) const MAX_SESSIONS: usize = 128;
const MAX_EXECUTIONS: usize = 128;
const MAX_TOMBSTONES: usize = 1024;

use north_runtime::{
    AdmissionGeneration, Change, Cursor, ExecutionId, Fingerprint, Observation, Owner, RequestKey,
    SessionId, Snapshot, State, StoreError, Stored, Submission,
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
/// Terminal records with no live retained result may be compacted into bounded
/// tombstones to free execution-table capacity while preserving idempotency and
/// conflict evidence. Tombstones never become fresh work. Live/pending/retained-ready
/// records are never reclaimed.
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
    tombstones: Vec<Tombstone>,
    scopes: Vec<reclaim::ScopeWatermark>,
    result_limits: Option<ResultLimits>,
}

pub(crate) struct Session {
    pub(crate) owner: Owner,
    pub(crate) id: SessionId,
    pub(crate) key: RequestKey,
    pub(crate) fingerprint: Fingerprint,
    pub(crate) open: bool,
    pub(crate) agent: Option<String>,
    pub(crate) generation: AdmissionGeneration,
    pub(crate) generation_floor: AdmissionGeneration,
}

struct Record {
    owner: Owner,
    id: ExecutionId,
    session: Option<SessionId>,
    key: RequestKey,
    fingerprint: Fingerprint,
    generation: AdmissionGeneration,
    value: Snapshot,
    retention: Option<north_runtime::RetentionPolicy>,
    output: result::Slot,
    events: Vec<(Cursor, Observation)>,
    native_bytes: usize,
    native_count: usize,
}

#[derive(Clone)]
struct Tombstone {
    owner: Owner,
    id: ExecutionId,
    session: Option<SessionId>,
    key: RequestKey,
    fingerprint: Fingerprint,
    generation: AdmissionGeneration,
    retention: Option<north_runtime::RetentionPolicy>,
    outcome: Option<north_runtime::Outcome>,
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
            let terminal = matches!(e.value.state(), State::Terminal(_));
            let output_reclaimable = !matches!(
                e.output,
                result::Slot::Reserved | result::Slot::Ready { .. }
            );
            terminal && output_reclaimable
        }) else {
            return false;
        };
        // Remove tombstones for closed sessions: session gate already makes them unreachable.
        let sessions = &self.sessions;
        self.tombstones.retain(|t| {
            t.session.as_ref().is_none_or(|sid| {
                sessions
                    .iter()
                    .any(|s| s.owner == t.owner && &s.id == sid && s.open)
            })
        });
        if self.tombstones.len() >= MAX_TOMBSTONES {
            return false;
        }
        let e = self.executions.remove(index);
        let outcome = match e.value.state() {
            State::Terminal(o) => Some(o),
            _ => None,
        };
        self.tombstones.push(Tombstone {
            owner: e.owner,
            id: e.id,
            session: e.session,
            key: e.key,
            fingerprint: e.fingerprint,
            generation: e.generation,
            retention: e.retention,
            outcome,
        });
        true
    }

    fn receipt(&self, owner: &Owner, request: &Submission) -> ResultOf<Option<ExecutionId>> {
        self.check_submission_floor(owner, request)?;
        if request.retention().is_some() && self.result_limits.is_none() {
            return Err(StoreError::Unsupported);
        }
        if let Some(e) = self.executions.iter().find(|e| {
            &e.owner == owner && e.session.as_ref() == request.session() && &e.key == request.key()
        }) {
            return if &e.fingerprint == request.fingerprint()
                && e.retention.as_ref() == request.retention()
                && e.generation == request.generation()
            {
                Ok(Some(e.id.clone()))
            } else {
                Err(StoreError::Conflict)
            };
        }
        if let Some(t) = self.tombstones.iter().find(|t| {
            &t.owner == owner && t.session.as_ref() == request.session() && &t.key == request.key()
        }) {
            return if &t.fingerprint == request.fingerprint()
                && t.retention.as_ref() == request.retention()
                && t.generation == request.generation()
            {
                Ok(Some(t.id.clone()))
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
