//! Byte reservations and local result ownership, under the authoritative tables lock.
use super::{Memory, ResultOf, Tables, lock};
use north_runtime::{
    Change, EncodedResult, ExecutionId, Outcome, Owner, RetentionPolicy, Revision, Snapshot, State,
    StoreError,
};
use std::{num::NonZeroUsize, time::Instant};

#[cfg(test)]
#[path = "../tests/private/result.rs"]
mod tests;
#[cfg(test)]
#[path = "../tests/private/result/extra.rs"]
mod tests_extra;

/// Explicit budgets for retained backing buffers and live result slots.
/// These budgets exclude reader copies and other process allocations.
#[derive(Clone, Copy, Debug)]
pub struct ResultLimits {
    owner_bytes: NonZeroUsize,
    total_bytes: NonZeroUsize,
    owner_results: NonZeroUsize,
    total_results: NonZeroUsize,
}

impl ResultLimits {
    /// Configure byte and result-count budgets for each owner and the store.
    ///
    /// # Errors
    /// Rejects an owner budget larger than the corresponding store budget.
    pub fn new(
        owner_bytes: NonZeroUsize,
        total_bytes: NonZeroUsize,
        owner_results: NonZeroUsize,
        total_results: NonZeroUsize,
    ) -> ResultOf<Self> {
        if owner_bytes > total_bytes || owner_results > total_results {
            return Err(StoreError::Limit);
        }
        Ok(Self {
            owner_bytes,
            total_bytes,
            owner_results,
            total_results,
        })
    }
}

pub(super) enum Slot {
    Vacant,
    Reserved,
    Ready {
        settled: Instant,
        body: EncodedResult,
    },
    Expired,
}

impl Memory {
    /// Opt into local retained behavior results. Limits are bytes for retained
    /// backing buffers or reservations, per canonical owner and in aggregate.
    /// They do not include the authorized reader's copy, unrelated state or RSS.
    ///
    /// # Errors
    /// Rejects a per-owner limit larger than the aggregate budget.
    pub fn with_result_limits(owner: NonZeroUsize, total: NonZeroUsize) -> ResultOf<Self> {
        if owner > total {
            return Err(StoreError::Limit);
        }
        Ok(Self {
            state: std::sync::Mutex::new(Tables {
                result_limits: Some(ResultLimits::new(
                    owner,
                    total,
                    NonZeroUsize::new(super::MAX_EXECUTIONS).ok_or(StoreError::Limit)?,
                    NonZeroUsize::new(super::MAX_EXECUTIONS).ok_or(StoreError::Limit)?,
                )?),
                ..Tables::default()
            }),
        })
    }

    /// Configure retained-result budgets explicitly.
    #[must_use]
    pub fn with_result_budgets(limits: ResultLimits) -> Self {
        Self {
            state: std::sync::Mutex::new(Tables {
                result_limits: Some(limits),
                ..Tables::default()
            }),
        }
    }

    pub(super) fn complete_result(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        expected: Revision,
        body: &mut Option<EncodedResult>,
    ) -> ResultOf<Snapshot> {
        let mut state = lock(&self.state)?;
        if state.result_limits.is_none() {
            return Err(StoreError::Unsupported);
        }
        let record = state
            .executions
            .iter_mut()
            .find(|r| &r.owner == owner && &r.id == id)
            .ok_or(StoreError::Missing)?;
        if record.value.revision() != expected
            || !matches!(record.value.state(), State::Active | State::Cancelling)
        {
            return Err(StoreError::Conflict);
        }
        let policy = record.retention.as_ref().ok_or(StoreError::Conflict)?;
        let value = body.as_ref().ok_or(StoreError::Conflict)?;
        if !matches!(record.output, Slot::Reserved)
            || value.contract() != policy.contract()
            || value.reservation() != policy.max_bytes().get()
        {
            return Err(StoreError::Conflict);
        }
        let (next, event) = record
            .value
            .advance(Change::Settle(Outcome::Completed))
            .map_err(|_| StoreError::Conflict)?;
        let event = event.ok_or(StoreError::Corrupt)?;
        // Fresh reserved Start and Terminal; native observations are not accepted
        // on a retained behavior. No allocation or quota decision after its effect.
        if record.events.len() >= record.events.capacity() {
            return Err(StoreError::Corrupt);
        }
        // No fallible operation after transfer; terminal, cursor and body share the CAS.
        let body = body.take().ok_or(StoreError::Conflict)?;
        record.output = Slot::Ready {
            settled: Instant::now(),
            body,
        };
        record.events.push((next.cursor(), event));
        record.value = next.clone();
        Ok(next)
    }
}

impl Tables {
    pub(super) fn reserve_result(
        &mut self,
        owner: &Owner,
        request: Option<&RetentionPolicy>,
    ) -> ResultOf<Slot> {
        let Some(policy) = request else {
            return Ok(Slot::Vacant);
        };
        let limits = self.result_limits.as_ref().ok_or(StoreError::Unsupported)?;
        let mut total = 0usize;
        let mut charged_to_owner = 0usize;
        let mut count = 0usize;
        let mut owner_count = 0usize;
        let now = Instant::now();
        // Receipts are already bounded. Read each authoritative record at most
        // once for reservation accounting; there is no second quota index.
        for record in &mut self.executions {
            let Some(policy) = record.retention.as_ref() else {
                continue;
            };
            record.output.reclaim_elapsed(policy, now)?;
            let bytes = match &record.output {
                Slot::Reserved => policy.max_bytes().get(),
                Slot::Ready { body, .. } => body.reservation(),
                Slot::Expired | Slot::Vacant => 0,
            };
            if matches!(record.output, Slot::Reserved | Slot::Ready { .. }) {
                count = count.checked_add(1).ok_or(StoreError::Limit)?;
                if &record.owner == owner {
                    owner_count = owner_count.checked_add(1).ok_or(StoreError::Limit)?;
                }
            }
            total = total.checked_add(bytes).ok_or(StoreError::Limit)?;
            if &record.owner == owner {
                charged_to_owner = charged_to_owner
                    .checked_add(bytes)
                    .ok_or(StoreError::Limit)?;
            }
        }
        let requested = policy.max_bytes().get();
        if count >= limits.total_results.get()
            || owner_count >= limits.owner_results.get()
            || total
                .checked_add(requested)
                .is_none_or(|n| n > limits.total_bytes.get())
            || charged_to_owner
                .checked_add(requested)
                .is_none_or(|n| n > limits.owner_bytes.get())
        {
            return Err(StoreError::Limit);
        }
        Ok(Slot::Reserved)
    }
}

impl Slot {
    pub(super) fn reclaim_elapsed(
        &mut self,
        policy: &RetentionPolicy,
        now: Instant,
    ) -> ResultOf<()> {
        if let Self::Ready { settled, .. } = self {
            let elapsed = now
                .checked_duration_since(*settled)
                .ok_or(StoreError::Corrupt)?;
            if elapsed >= policy.lifetime().duration() {
                *self = Self::Expired;
            }
        }
        Ok(())
    }
}

impl Tables {
    pub(super) fn read_result(
        &mut self,
        scope: &north_runtime::ResultReadScope,
    ) -> ResultOf<north_runtime::RetainedStatus> {
        use north_runtime::RetainedStatus;
        if scope.revoked()
            || scope
                .session()
                .is_some_and(|id| !self.contains(scope.owner(), id))
        {
            return Err(StoreError::Missing);
        }
        if let Some(tombstone) = self.tombstones.iter().find(|t| {
            &t.owner == scope.owner()
                && t.session.as_ref() == scope.session()
                && &t.id == scope.execution()
                && scope.matches_receipt(&t.key, &t.fingerprint, t.retention.as_ref())
        }) {
            if tombstone
                .retention
                .as_ref()
                .is_none_or(|p| p.contract() != scope.contract())
            {
                return Err(StoreError::Missing);
            }
            if scope.revoked() {
                return Err(StoreError::Missing);
            }
            return match tombstone.outcome {
                Some(north_runtime::Outcome::Completed) => Ok(RetainedStatus::Expired),
                Some(outcome) => Ok(RetainedStatus::Unavailable(outcome)),
                None => Ok(RetainedStatus::Pending),
            };
        }
        let record = self
            .executions
            .iter_mut()
            .find(|r| {
                &r.owner == scope.owner()
                    && r.session.as_ref() == scope.session()
                    && &r.id == scope.execution()
                    && scope.matches_receipt(&r.key, &r.fingerprint, r.retention.as_ref())
            })
            .ok_or(StoreError::Missing)?;
        let policy = record
            .retention
            .as_ref()
            .filter(|p| p.contract() == scope.contract())
            .ok_or(StoreError::Missing)?;
        record.output.reclaim_elapsed(policy, Instant::now())?;
        let status = match (&record.output, record.value.state()) {
            (Slot::Reserved, State::Admitted | State::Active | State::Cancelling) => {
                RetainedStatus::Pending
            }
            (Slot::Vacant, State::Terminal(outcome)) => RetainedStatus::Unavailable(outcome),
            (Slot::Expired, State::Terminal(Outcome::Completed)) => RetainedStatus::Expired,
            (Slot::Ready { body, .. }, State::Terminal(Outcome::Completed)) => {
                let mut disclosed = Vec::new();
                disclosed
                    .try_reserve_exact(body.bytes().len())
                    .map_err(|_| StoreError::Limit)?;
                disclosed.extend_from_slice(body.bytes());
                RetainedStatus::Ready(disclosed)
            }
            _ => return Err(StoreError::Corrupt),
        };
        // Still under the authoritative lock: Close cannot intervene. Check expiry
        // again after the bounded copy; a revoked grant never receives even a status.
        record.output.reclaim_elapsed(policy, Instant::now())?;
        if scope.revoked() {
            return Err(StoreError::Missing);
        }
        if matches!(record.output, Slot::Expired) {
            return Ok(RetainedStatus::Expired);
        }
        Ok(status)
    }
}
