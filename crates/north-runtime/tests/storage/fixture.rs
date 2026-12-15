//! Public Store implementation for deterministic runtime fault injection.
use super::{
    Admission, Change, Cursor, ExecutionId, Fingerprint, Infallible, Memory, NonZeroUsize,
    Observation, Ordering, Owner, Record, RequestKey, ResultOf, ResultRejection, Revision, Session,
    SessionId, Snapshot, State, Store, StoreError, Submission, lock,
};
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
                && state.executions.iter().any(|e| {
                    &e.owner == owner && &e.id == id && e.session.as_ref() == Some(session)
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
    async fn admit(&self, owner: &Owner, request: &Submission) -> ResultOf<Admission> {
        {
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
        }
        if let Some(wait) = &self.after_commit {
            wait.pause().await?;
        }
        Ok(Admission::Fresh(request.execution().clone()))
    }
    fn snapshot(
        &self,
        owner: &Owner,
        id: &ExecutionId,
    ) -> impl std::future::Future<Output = ResultOf<Snapshot>> + Send {
        on_poll(move || self.read(owner, id, |e| Ok(e.value.clone())))
    }
    async fn change(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        expected: Revision,
        change: Change,
    ) -> ResultOf<Snapshot> {
        if change == Change::Start && self.reject_start.load(Ordering::SeqCst) {
            return Err(StoreError::Conflict);
        }
        if matches!(&change, Change::CompleteWithResult(_))
            && let Some(wait) = &self.before_result
        {
            wait.pause().await?;
        }
        if matches!(&change, Change::CompleteWithResult(_))
            && let Some(rejection) = self.result_rejection
        {
            return Err(match rejection {
                ResultRejection::Capacity => StoreError::ResultCapacity,
                ResultRejection::OtherLimit => StoreError::Limit,
            });
        }
        let (next, cancelling) = {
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
            (next, cancelling)
        };
        if cancelling && let Some(wait) = &self.after_cancel {
            wait.pause().await?;
        }
        Ok(next)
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
                Ok(e.events.iter().find(|(cursor, _)| *cursor > after).cloned())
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

// Only the cancelled-before-CAS path is modeled here. The fixture has no
// result storage; exercising a successful retained write/read is a test fault.
impl north_runtime::RetainedResultStore for Memory {
    type Error = Infallible;

    fn read_retained(
        &self,
        _owner: &Owner,
        _session: Option<&SessionId>,
        _id: &ExecutionId,
        _as_of_unix_millis: u64,
    ) -> impl std::future::Future<Output = ResultOf<north_runtime::RetainedStatus>> + Send {
        std::future::ready(Err(StoreError::Corrupt))
    }
}
