//! The public store port uses bounded in-process operations on first poll.
use std::{convert::Infallible, num::NonZeroUsize};

use north_runtime::{
    Admission, Change, Cursor, ExecutionId, Fingerprint, Observation, Outcome, Owner, RequestKey,
    RetainedResultStore, RetainedStatus, Revision, SessionId, Snapshot, State, Store, StoreError,
    Submission,
};

use super::{MAX_EXECUTIONS, MAX_SESSIONS, Memory, Record, ResultOf, Session, codec, lock};

fn on_poll<T, F>(operation: F) -> impl std::future::Future<Output = ResultOf<T>> + Send
where
    F: FnOnce() -> ResultOf<T> + Send,
{
    let mut operation = Some(operation);
    std::future::poll_fn(move |_| {
        std::task::Poll::Ready(
            operation
                .take()
                .ok_or(StoreError::Corrupt)
                .and_then(|run| run()),
        )
    })
}

impl Store for Memory {
    type Error = Infallible;

    fn create(
        &self,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        session: &SessionId,
    ) -> impl std::future::Future<Output = ResultOf<SessionId>> + Send {
        on_poll(move || {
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
            if sessions.len() >= MAX_SESSIONS {
                return Err(StoreError::Limit);
            }
            sessions.push(Session {
                owner: owner.clone(),
                key: key.clone(),
                fingerprint: fingerprint.clone(),
                id: session.clone(),
                open: true,
            });
            Ok(session.clone())
        })
    }
    fn exists(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> impl std::future::Future<Output = ResultOf<bool>> + Send {
        on_poll(move || Ok(lock(&self.state)?.contains(owner, session)))
    }
    fn close(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> impl std::future::Future<Output = ResultOf<()>> + Send {
        on_poll(move || {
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
        })
    }
    fn belongs_to_session(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        session: &SessionId,
    ) -> impl std::future::Future<Output = ResultOf<bool>> + Send {
        on_poll(move || {
            let state = lock(&self.state)?;
            Ok(state.contains(owner, session)
                && state.executions.iter().any(|record| {
                    (&record.owner, &record.id, record.session.as_ref())
                        == (owner, id, Some(session))
                }))
        })
    }
    fn receipt(
        &self,
        owner: &Owner,
        request: &Submission,
    ) -> impl std::future::Future<Output = ResultOf<Option<ExecutionId>>> + Send {
        on_poll(move || lock(&self.state)?.receipt(owner, request))
    }
    fn admit(
        &self,
        owner: &Owner,
        request: &Submission,
    ) -> impl std::future::Future<Output = ResultOf<Admission>> + Send {
        on_poll(move || {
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
            if entries.len() >= MAX_EXECUTIONS {
                return Err(StoreError::Limit);
            }
            entries.push(Record {
                owner: owner.clone(),
                id: request.execution().clone(),
                session: request.session().cloned(),
                key: request.key().clone(),
                fingerprint: request.fingerprint().clone(),
                value: Snapshot::admitted(),
                events: Vec::new(),
                native_bytes: 0,
                native_count: 0,
                result: None,
            });
            Ok(Admission::Fresh(request.execution().clone()))
        })
    }
    fn snapshot(
        &self,
        owner: &Owner,
        id: &ExecutionId,
    ) -> impl std::future::Future<Output = ResultOf<Snapshot>> + Send {
        on_poll(move || self.read(owner, id, |e| Ok(e.value.clone())))
    }
    fn change(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        expected: Revision,
        change: Change,
    ) -> impl std::future::Future<Output = ResultOf<Snapshot>> + Send {
        on_poll(move || {
            let mut state = lock(&self.state)?;
            let records = &mut state.executions;
            let e = records
                .iter_mut()
                .find(|e| &e.owner == owner && &e.id == id)
                .ok_or(StoreError::Missing)?;
            if e.value.revision() != expected {
                return Err(StoreError::Conflict);
            }
            let (change, result) = match change {
                Change::CompleteWithResult(value) => {
                    if e.value.state() != State::Active {
                        return Err(StoreError::Conflict);
                    }
                    (Change::Settle(Outcome::Completed), Some(value))
                }
                other => (other, None),
            };
            let (change, bytes, count) = codec::prepare(e, change)?;
            let (next, event) = e.value.advance(change).map_err(|_| StoreError::Conflict)?;
            if let Some(event) = event {
                e.events.push((next.cursor(), event));
            }
            e.value = next.clone();
            e.native_bytes = bytes;
            e.native_count = count;
            e.result = result;
            Ok(next)
        })
    }
    fn next(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        after: Cursor,
    ) -> impl std::future::Future<Output = ResultOf<Option<(Cursor, Observation)>>> + Send {
        on_poll(move || {
            self.read(owner, id, |e| {
                if after > e.value.cursor() {
                    return Err(StoreError::Conflict);
                }
                if after == e.value.cursor() {
                    return Ok(None);
                }
                // Memory retains every observation, starting at cursor one.
                let index = usize::try_from(after.get()).map_err(|_| StoreError::Corrupt)?;
                let event = e.events.get(index).ok_or(StoreError::Corrupt)?;
                if event.0.get().checked_sub(1) != Some(after.get()) {
                    return Err(StoreError::Corrupt);
                }
                Ok(Some(event.clone()))
            })
        })
    }
    fn pending(
        &self,
        owner: &Owner,
        bound: NonZeroUsize,
    ) -> impl std::future::Future<Output = ResultOf<Vec<(ExecutionId, Snapshot)>>> + Send {
        on_poll(move || {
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
        })
    }
}

impl RetainedResultStore for Memory {
    type Error = Infallible;

    fn read_retained(
        &self,
        owner: &Owner,
        session: Option<&SessionId>,
        id: &ExecutionId,
        as_of_unix_millis: u64,
    ) -> impl std::future::Future<Output = ResultOf<RetainedStatus>> + Send {
        on_poll(move || {
            let state = lock(&self.state)?;
            if session.is_some_and(|session| !state.contains(owner, session)) {
                return Err(StoreError::Missing);
            }
            let record = state
                .executions
                .iter()
                .find(|e| &e.owner == owner && e.session.as_ref() == session && &e.id == id)
                .ok_or(StoreError::Missing)?;
            match (&record.result, record.value.state()) {
                (None, State::Terminal(_)) => Ok(RetainedStatus::Absent),
                (None, _) => Ok(RetainedStatus::Pending),
                (Some(value), State::Terminal(Outcome::Completed)) => {
                    if as_of_unix_millis >= value.expires_at_unix_millis().get() {
                        Ok(RetainedStatus::Expired)
                    } else {
                        Ok(RetainedStatus::Ready(value.clone()))
                    }
                }
                (Some(_), _) => Err(StoreError::Corrupt),
            }
        })
    }
}
