//! Retained result slots share the authoritative execution lock.
use super::{Memory, Record, ResultOf, Tables, lock, store::on_poll};
use north_runtime::{
    Change, ExecutionId, MAX_OWNER_RESULT_SLOTS, MAX_RESULT_SLOTS, Outcome, Owner,
    RetainedResultStore, RetainedStatus, RetainedValue, RetentionPolicy, SessionId, State,
    StoreError, UtcMillis,
};
use std::convert::Infallible;

pub(super) enum Slot {
    Empty,
    Reserved,
    Ready(RetainedValue),
    Expired(UtcMillis),
}

fn sample(floor: Option<UtcMillis>) -> ResultOf<UtcMillis> {
    let now = UtcMillis::try_from(std::time::SystemTime::now())
        .map_err(|_| StoreError::ClockUnavailable)?;
    valid_sample(now, floor)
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
        if policy.is_none() {
            return Ok(Slot::Empty);
        }
        let now = sample(self.result_floor)?;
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
                || value.contract() != policy.contract()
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
        clock: impl FnOnce(Option<UtcMillis>) -> ResultOf<UtcMillis>,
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
        let completed = State::Terminal(Outcome::Completed);
        match (policy, &record.result, record.value.state()) {
            (Some(policy), Slot::Expired(deadline), state)
                if state == completed
                    && deadline.get() >= policy.ttl().get()
                    && self.result_floor.is_some_and(|floor| *deadline <= floor) =>
            {
                Ok(RetainedStatus::Expired)
            }
            (Some(policy), Slot::Ready(value), state)
                if state == completed
                    && value.contract() == policy.contract()
                    && value.expires_at().get() >= policy.ttl().get() =>
            {
                if self
                    .result_floor
                    .is_some_and(|floor| value.expires_at() <= floor)
                {
                    return Ok(RetainedStatus::Expired);
                }
                let now = clock(self.result_floor)?;
                if value.expires_at() <= now {
                    self.result_floor = Some(now);
                    Ok(RetainedStatus::Expired)
                } else {
                    Ok(RetainedStatus::Ready(value.clone()))
                }
            }
            (None, Slot::Empty, State::Terminal(_))
            | (
                Some(_),
                Slot::Empty,
                State::Terminal(Outcome::Failed | Outcome::Cancelled | Outcome::Indeterminate),
            ) => Ok(RetainedStatus::Absent),
            (None, Slot::Empty, State::Admitted | State::Active | State::Cancelling)
            | (Some(_), Slot::Reserved, State::Admitted | State::Active | State::Cancelling) => {
                Ok(RetainedStatus::Pending)
            }
            _ => Err(StoreError::Corrupt),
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
        on_poll(move || lock(&self.state)?.read_result(owner, session, id, sample))
    }
}

#[cfg(test)]
mod tests;
