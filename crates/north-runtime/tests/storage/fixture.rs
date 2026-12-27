//! Public Store implementation for deterministic runtime fault injection.
use super::{
    Admission, Change, Cursor, ExecutionId, Fingerprint, Infallible, Memory, NonZeroUsize,
    Observation, Ordering, Owner, Record, RequestKey, ResultOf, Revision, Session, SessionId,
    SessionKind, Snapshot, State, Store, StoreError, Submission, lock,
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
    fn session_kind(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> impl std::future::Future<Output = ResultOf<Option<SessionKind>>> + Send {
        on_poll(move || {
            Ok(lock(&self.state)?
                .sessions
                .iter()
                .find(|entry| &entry.owner == owner && &entry.id == session && entry.open)
                .and_then(|entry| SessionKind::from_bound(&entry.fingerprint)))
        })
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
        on_poll(move || {
            if let Some(reads) = &self.reads {
                reads.record(owner, id, false);
            }
            self.read(owner, id, |e| Ok(e.value.clone()))
        })
    }
    async fn change(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        expected: Revision,
        change: Change<'_>,
    ) -> ResultOf<Snapshot> {
        if change == Change::Start && self.reject_start.load(Ordering::SeqCst) {
            return Err(StoreError::Conflict);
        }
        let (next, changed) = self.update(owner, id, |current| {
            if current.revision() != expected {
                return Err(StoreError::Conflict);
            }
            Ok(Some(change))
        })?;
        if changed && let Some(wait) = &self.after_cancel {
            wait.pause().await?;
        }
        Ok(next)
    }
    async fn request_cancel(&self, owner: &Owner, id: &ExecutionId) -> ResultOf<Snapshot> {
        let (next, changed) =
            self.update(owner, id, |current| {
                Ok(matches!(current.state(), State::Admitted | State::Active)
                    .then_some(Change::Cancel))
            })?;
        if changed && let Some(wait) = &self.after_cancel {
            wait.pause().await?;
        }
        Ok(next)
    }
    async fn next(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        after: Cursor,
    ) -> ResultOf<Option<(Cursor, Observation)>> {
        if let Some(reads) = &self.reads {
            reads.record(owner, id, true);
        }
        let next = self.read(owner, id, |e| {
            if after > e.value.cursor() {
                return Err(StoreError::Conflict);
            }
            Ok(e.events.iter().find(|(cursor, _)| *cursor > after).cloned())
        })?;
        if next.is_none()
            && let Some(wait) = self
                .reads
                .as_ref()
                .and_then(|reads| reads.after_empty(owner, id))
        {
            wait.pause().await?;
        }
        Ok(next)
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

impl Memory {
    fn update<'a>(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        decide: impl FnOnce(&Snapshot) -> ResultOf<Option<Change<'a>>>,
    ) -> ResultOf<(Snapshot, bool)> {
        let mut state = lock(&self.state)?;
        let record = state
            .executions
            .iter_mut()
            .find(|entry| &entry.owner == owner && &entry.id == id)
            .ok_or(StoreError::Missing)?;
        let Some(change) = decide(&record.value)? else {
            return Ok((record.value.clone(), false));
        };
        let cancelling = change == Change::Cancel;
        let (next, event) = record
            .value
            .advance(change)
            .map_err(|_| StoreError::Conflict)?;
        if let Some(event) = event {
            record.events.push((next.cursor(), event));
        }
        record.value = next.clone();
        Ok((next, cancelling))
    }
}
