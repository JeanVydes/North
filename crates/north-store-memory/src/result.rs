//! Retained result slots share the authoritative execution lock.
use super::{Memory, Record, ResultOf, Tables, lock, store::on_poll};
use north_runtime::{
    Change, ExecutionId, Outcome, Owner, RetainedResultStore, RetainedStatus, RetainedValue,
    RetentionPolicy, SessionId, State, StoreError, UtcMillis,
    retained_read::{self, Expiry},
};
use std::convert::Infallible;

const MAX_OWNER_RESULT_SLOTS: usize = 64;
const MAX_RESULT_SLOTS: usize = 128;
const MAX_RESULT_TTL_MS: u64 = 86_400_000;
const MAX_RESULT_BYTES: usize = 16 * 1024;

pub(super) enum Slot {
    Empty,
    Reserved,
    Ready(RetainedValue),
    Expired(UtcMillis),
}

fn sample(floor: Option<UtcMillis>) -> ResultOf<UtcMillis> {
    valid_sample(read_clock()?, floor)
}

fn read_clock() -> ResultOf<UtcMillis> {
    UtcMillis::try_from(std::time::SystemTime::now()).map_err(|_| StoreError::ClockUnavailable)
}

fn valid_sample(now: UtcMillis, floor: Option<UtcMillis>) -> ResultOf<UtcMillis> {
    if floor.is_some_and(|prior| now < prior) {
        return Err(StoreError::ClockRollback);
    }
    Ok(now)
}

impl Slot {
    fn expired(&self, now: UtcMillis) -> bool {
        matches!(self, Self::Ready(value) if value.expires_at() <= now)
    }

    fn occupied(&self, now: UtcMillis) -> bool {
        matches!(self, Self::Reserved | Self::Ready(_)) && !self.expired(now)
    }
}

impl Tables {
    pub(super) fn reserve_result(
        &mut self,
        owner: &Owner,
        policy: Option<&RetentionPolicy>,
    ) -> ResultOf<Slot> {
        let Some(policy) = policy else {
            return Ok(Slot::Empty);
        };
        if policy.max_encoded_bytes().get() > MAX_RESULT_BYTES
            || policy.ttl().get() > MAX_RESULT_TTL_MS
        {
            return Err(StoreError::Limit);
        }
        let now = sample(self.result_floor)?;
        policy
            .ttl()
            .expires_at(now)
            .map_err(|_| StoreError::ClockUnavailable)?;
        self.reserve_at(owner, now)
    }

    fn reserve_at(&mut self, owner: &Owner, now: UtcMillis) -> ResultOf<Slot> {
        let live = self.executions.iter().filter(|e| e.result.occupied(now));
        if live.clone().count() >= MAX_RESULT_SLOTS
            || live.filter(|e| &e.owner == owner).count() >= MAX_OWNER_RESULT_SLOTS
        {
            return Err(StoreError::ResultCapacity);
        }
        for record in &mut self.executions {
            if let Slot::Ready(value) = &record.result
                && value.expires_at() <= now
            {
                record.result = Slot::Expired(value.expires_at());
            }
        }
        self.result_floor = Some(now);
        Ok(Slot::Reserved)
    }
}

pub(super) fn prepare(
    record: &Record,
    change: Change,
    floor: Option<UtcMillis>,
) -> ResultOf<(Change, Option<(RetainedValue, UtcMillis)>)> {
    match change {
        Change::CompleteWithResult(value) => {
            let policy = record.retention.as_ref().ok_or(StoreError::Conflict)?;
            if !matches!(record.result, Slot::Reserved)
                || record.value.state() != State::Active
                || !policy.accepts(&value)
            {
                return Err(StoreError::Conflict);
            }
            let now = sample(floor)?;
            let expires = policy
                .ttl()
                .expires_at(now)
                .map_err(|_| StoreError::ClockUnavailable)?;
            Ok((
                Change::Settle(Outcome::Completed),
                Some((RetainedValue::new(value, expires), now)),
            ))
        }
        Change::Settle(Outcome::Completed) if matches!(record.result, Slot::Reserved) => {
            Err(StoreError::Conflict)
        }
        other => Ok((other, None)),
    }
}

impl Tables {
    fn read_result(
        &mut self,
        owner: &Owner,
        session: Option<&SessionId>,
        id: &ExecutionId,
        clock: impl FnOnce() -> ResultOf<UtcMillis>,
    ) -> ResultOf<RetainedStatus> {
        if session.is_some_and(|session| !self.contains(owner, session)) {
            return Err(StoreError::Missing);
        }
        let record = self
            .executions
            .iter()
            .find(|e| (&e.owner, e.session.as_ref(), &e.id) == (owner, session, id))
            .ok_or(StoreError::Missing)?;
        let policy = record.retention.as_ref();
        let at = record.value.state();
        let (deadline, value) = match &record.result {
            Slot::Reserved | Slot::Empty => {
                return retained_read::without_result(
                    at,
                    policy,
                    matches!(record.result, Slot::Reserved),
                );
            }
            Slot::Expired(deadline) => (*deadline, None),
            Slot::Ready(result) => (result.expires_at(), Some(result)),
        };
        let policy = retained_read::validate_deadline(at, policy, deadline)?;
        if value.is_some_and(|result| {
            result.contract() != policy.contract()
                || result.bytes().len() > policy.max_encoded_bytes().get()
        }) {
            return Err(StoreError::Corrupt);
        }
        let floor = self.result_floor;
        let initial = retained_read::expiry(deadline, value.is_none(), floor, None)?;
        let expiry = if initial == Expiry::NeedsSample {
            retained_read::expiry(deadline, value.is_none(), floor, Some(clock()?))?
        } else {
            initial
        };
        match expiry {
            Expiry::Confirmed => Ok(RetainedStatus::Expired),
            Expiry::Observed(now) => {
                self.result_floor = Some(now);
                Ok(RetainedStatus::Expired)
            }
            Expiry::Ready => value
                .cloned()
                .map(RetainedStatus::Ready)
                .ok_or(StoreError::Corrupt),
            Expiry::NeedsSample => Err(StoreError::Corrupt),
        }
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
        on_poll(move || lock(&self.state)?.read_result(owner, session, id, read_clock))
    }
}

#[cfg(test)]
mod tests;
