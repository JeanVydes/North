//! Scoped result handling for the existing fault-injection store.
use super::{
    Change, ExecutionId, Infallible, Memory, Owner, Record, ResultOf, SessionId, State, StoreError,
    lock, on_poll,
};
use north_runtime::{Outcome, RetainedResultStore, RetainedStatus, RetainedValue, UtcMillis};

pub(super) fn now() -> ResultOf<UtcMillis> {
    UtcMillis::try_from(std::time::SystemTime::now()).map_err(|_| StoreError::ClockUnavailable)
}

pub(super) fn prepare_result(
    record: &Record,
    change: Change,
) -> ResultOf<(Change, Option<RetainedValue>)> {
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
