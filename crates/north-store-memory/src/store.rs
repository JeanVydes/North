//! The public store port uses bounded in-process operations on first poll.
use std::{convert::Infallible, num::NonZeroUsize};

use north_runtime::{
    Admission, Change, Cursor, ExecutionId, Fingerprint, Observation, Owner, RequestKey, Revision,
    SessionId, SessionKind, Snapshot, State, Store, StoreError, Submission,
};

use super::{MAX_EXECUTIONS, MAX_SESSIONS, Memory, Record, ResultOf, Session, lock};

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

    fn check_result_support(&self) -> ResultOf<()> {
        lock(&self.state)?
            .result_limits
            .as_ref()
            .map(|_| ())
            .ok_or(StoreError::Unsupported)
    }

    fn read_retained(
        &self,
        scope: &north_runtime::ResultReadScope,
    ) -> impl std::future::Future<Output = ResultOf<north_runtime::RetainedStatus>> + Send {
        on_poll(move || lock(&self.state)?.read_result(scope))
    }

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
                agent: None,
            });
            Ok(session.clone())
        })
    }

    fn create_with_agent(
        &self,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        session: &SessionId,
        agent: &str,
    ) -> impl std::future::Future<Output = ResultOf<SessionId>> + Send {
        let agent = agent.to_owned();
        on_poll(move || {
            let mut state = lock(&self.state)?;
            let sessions = &mut state.sessions;
            if let Some(s) = sessions.iter().find(|s| &s.owner == owner && &s.key == key) {
                return if s.open && &s.fingerprint == fingerprint {
                    match &s.agent {
                        Some(existing) if existing == &agent => Ok(s.id.clone()),
                        Some(_) => Err(StoreError::Conflict),
                        None => Err(StoreError::Conflict),
                    }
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
                agent: Some(agent),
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

    fn session_kind(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> impl std::future::Future<Output = ResultOf<Option<SessionKind>>> + Send {
        on_poll(move || lock(&self.state)?.session_kind_of(owner, session))
    }

    fn session_agent(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> impl std::future::Future<Output = ResultOf<Option<String>>> + Send {
        on_poll(move || lock(&self.state)?.session_agent_of(owner, session))
    }

    fn record_session_agent(
        &self,
        owner: &Owner,
        session: &SessionId,
        agent: &str,
    ) -> impl std::future::Future<Output = ResultOf<()>> + Send {
        let agent = agent.to_owned();
        on_poll(move || lock(&self.state)?.record_session_agent_for(owner, session, agent))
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
            for record in &mut state.executions {
                if &record.owner == owner && record.session.as_ref() == Some(session) {
                    record.output = super::result::Slot::Vacant;
                }
            }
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
            if state
                .executions
                .iter()
                .any(|e| &e.owner == owner && &e.id == request.execution())
            {
                return Err(StoreError::Conflict);
            }
            // Reclaim eligible payloads even when the independent receipt table
            // is full. An unsuccessful admission never inserts a reservation.
            let output = state.reserve_result(owner, request.retention())?;
            if state.executions.len() >= MAX_EXECUTIONS && !state.reclaim_closed_terminal() {
                return Err(StoreError::Limit);
            }
            let mut events = Vec::new();
            if request.retention().is_some() {
                // A retained behavior emits at most Start and Terminal. A late
                // allocation failure must not lose a known result after its effect.
                events.try_reserve_exact(2).map_err(|_| StoreError::Limit)?;
            }
            state
                .executions
                .try_reserve(1)
                .map_err(|_| StoreError::Limit)?;
            state.executions.push(Record {
                owner: owner.clone(),
                id: request.execution().clone(),
                session: request.session().cloned(),
                key: request.key().clone(),
                fingerprint: request.fingerprint().clone(),
                value: Snapshot::admitted(),
                retention: request.retention().cloned(),
                output,
                events,
                native_bytes: 0,
                native_count: 0,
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
        change: Change<'_>,
    ) -> impl std::future::Future<Output = ResultOf<Snapshot>> + Send {
        on_poll(move || {
            if let Change::CompleteRetained(body) = change {
                return self.complete_result(owner, id, expected, body);
            }
            self.update(owner, id, |current| {
                if current.revision() != expected {
                    return Err(StoreError::Conflict);
                }
                Ok(Some(change))
            })
        })
    }
    fn request_cancel(
        &self,
        owner: &Owner,
        id: &ExecutionId,
    ) -> impl std::future::Future<Output = ResultOf<Snapshot>> + Send {
        on_poll(move || {
            self.update(owner, id, |current| {
                Ok(matches!(current.state(), State::Admitted | State::Active)
                    .then_some(Change::Cancel))
            })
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
