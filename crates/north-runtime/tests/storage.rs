//! Public store conformance with a model that has no durable backend.
mod contract;

use std::{cell::RefCell, convert::Infallible, num::NonZeroUsize};

use north_runtime::{
    Admission, Change, Cursor, ExecutionId, Fingerprint, Observation, Owner, RequestKey, Revision,
    SessionId, Snapshot, State, Store, StoreError, Stored, Submission,
};

type ResultOf<T> = Stored<T, Infallible>;

#[derive(Default)]
struct Memory {
    sessions: RefCell<Vec<Session>>,
    executions: RefCell<Vec<Record>>,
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

impl Memory {
    fn read<T>(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        read: impl FnOnce(&Record) -> ResultOf<T>,
    ) -> ResultOf<T> {
        let records = self.executions.borrow();
        read(
            records
                .iter()
                .find(|e| &e.owner == owner && &e.id == id)
                .ok_or(StoreError::Missing)?,
        )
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
        let mut sessions = self.sessions.borrow_mut();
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
        Ok(self
            .sessions
            .borrow()
            .iter()
            .any(|s| &s.owner == owner && &s.id == session && s.open))
    }
    fn close(&self, owner: &Owner, session: &SessionId) -> ResultOf<()> {
        if self.executions.borrow().iter().any(|e| {
            &e.owner == owner
                && e.session.as_ref() == Some(session)
                && !matches!(e.value.state(), State::Terminal(_))
        }) {
            return Err(StoreError::Conflict);
        }
        let mut sessions = self.sessions.borrow_mut();
        let s = sessions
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
        Ok(self.exists(owner, session)?
            && self
                .executions
                .borrow()
                .iter()
                .any(|e| &e.owner == owner && &e.id == id && e.session.as_ref() == Some(session)))
    }
    fn receipt(&self, owner: &Owner, request: &Submission) -> ResultOf<Option<ExecutionId>> {
        if let Some(session) = request.session()
            && !self.exists(owner, session)?
        {
            return Err(StoreError::Missing);
        }
        let entries = self.executions.borrow();
        if let Some(e) = entries.iter().find(|e| {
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
    fn admit(&self, owner: &Owner, request: &Submission) -> ResultOf<Admission> {
        if let Some(id) = self.receipt(owner, request)? {
            return Ok(Admission::Replay(id));
        }
        let mut entries = self.executions.borrow_mut();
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
        Ok(Admission::Fresh(request.execution().clone()))
    }
    fn snapshot(&self, owner: &Owner, id: &ExecutionId) -> ResultOf<Snapshot> {
        self.read(owner, id, |e| Ok(e.value))
    }
    fn change(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        expected: Revision,
        change: Change,
    ) -> ResultOf<Snapshot> {
        let mut records = self.executions.borrow_mut();
        let e = records
            .iter_mut()
            .find(|e| &e.owner == owner && &e.id == id)
            .ok_or(StoreError::Missing)?;
        if e.value.revision() != expected {
            return Err(StoreError::Conflict);
        }
        let (next, event) = e.value.advance(change).map_err(|_| StoreError::Conflict)?;
        if let Some(event) = event {
            e.events.push((next.cursor(), event));
        }
        e.value = next;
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
        for e in self
            .executions
            .borrow()
            .iter()
            .filter(|e| &e.owner == owner && !matches!(e.value.state(), State::Terminal(_)))
        {
            if pending.len() >= bound.get() {
                return Err(StoreError::Limit);
            }
            pending.push((e.id.clone(), e.value));
        }
        Ok(pending)
    }
}

#[test]
fn contract_holds_without_durable_storage() -> Result<(), Box<dyn std::error::Error>> {
    contract::assert_store_contract(&Memory::default())
}
