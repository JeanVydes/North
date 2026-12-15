//! Public Store implementation for deterministic runtime fault injection.
//! Its single retained slot exercises the runtime contract, not restart or clock-rollback conformance.
use super::{
    Admission, Change, Cursor, ExecutionId, Fingerprint, Infallible, Memory, NonZeroUsize,
    Observation, Ordering, Owner, Record, RequestKey, ResultOf, Revision, Session, SessionId,
    Snapshot, State, Store, StoreError, Submission, lock,
};
use north_runtime::{Outcome, RetainedResultStore, RetainedStatus, RetainedValue, UtcMillis};

pub(super) const RETAINED_BYTES: NonZeroUsize = NonZeroUsize::MIN.saturating_add(16_384);
const RETAINED_TTL_MS: u64 = 60_000;

fn now() -> ResultOf<UtcMillis> {
    UtcMillis::try_from(std::time::SystemTime::now()).map_err(|_| StoreError::ClockUnavailable)
}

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
    const RETAINED_RESULTS: bool = true;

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
            let retention = request.retention();
            if let Some(policy) = retention {
                if policy.max_encoded_bytes() > RETAINED_BYTES
                    || policy.ttl().get() > RETAINED_TTL_MS
                {
                    return Err(StoreError::Limit);
                }
                policy
                    .ttl()
                    .expires_at(now()?)
                    .map_err(|_| StoreError::ClockUnavailable)?;
                // The fixture reserves one retained record for its entire lifetime.
                if entries.iter().any(|entry| entry.retention.is_some()) {
                    return Err(StoreError::ResultCapacity);
                }
            }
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
                retention: retention.cloned(),
                result: None,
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
            let (change, result) = prepare_result(e, change)?;
            let (next, event) = e.value.advance(change).map_err(|_| StoreError::Conflict)?;
            if let Some(result) = result {
                e.result = Some(result);
            }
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

fn prepare_result(record: &Record, change: Change) -> ResultOf<(Change, Option<RetainedValue>)> {
    match change {
        Change::CompleteWithResult(value) => {
            let policy = record.retention.as_ref().ok_or(StoreError::Conflict)?;
            if record.value.state() != State::Active || !policy.accepts(&value) {
                return Err(StoreError::Conflict);
            }
            let expiry = policy
                .ttl()
                .expires_at(now()?)
                .map_err(|_| StoreError::ClockUnavailable)?;
            Ok((
                Change::Settle(Outcome::Completed),
                Some(RetainedValue::new(value, expiry)),
            ))
        }
        Change::Settle(Outcome::Completed) if record.retention.is_some() => {
            Err(StoreError::Conflict)
        }
        other => Ok((other, None)),
    }
}

impl RetainedResultStore for Memory {
    type Error = Infallible;

    fn read_retained(
        &self,
        owner: &Owner,
        session: Option<&SessionId>,
        id: &ExecutionId,
    ) -> impl std::future::Future<Output = ResultOf<RetainedStatus>> + Send {
        on_poll(move || {
            let state = lock(&self.state)?;
            if session.is_some_and(|id| !state.contains(owner, id)) {
                return Err(StoreError::Missing);
            }
            let record = state
                .executions
                .iter()
                .find(|entry| {
                    (&entry.owner, entry.session.as_ref(), &entry.id) == (owner, session, id)
                })
                .ok_or(StoreError::Missing)?;
            match &record.result {
                Some(value) if now()? < value.expires_at() => {
                    Ok(RetainedStatus::Ready(value.clone()))
                }
                Some(_) => Ok(RetainedStatus::Expired),
                None if matches!(record.value.state(), State::Terminal(_)) => {
                    Ok(RetainedStatus::Absent)
                }
                None => Ok(RetainedStatus::Pending),
            }
        })
    }
}
