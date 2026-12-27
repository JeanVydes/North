//! Shared atomic table operations reused by [`super::Memory`] and [`super::PersistentMemory`].

use std::num::NonZeroUsize;

use north_runtime::{
    Admission, Change, Cursor, ExecutionId, Observation, Outcome, Owner, SessionId, Snapshot,
    State, StoreError, Submission,
};

use super::{MAX_EXECUTIONS, Record, ResultOf, Tables, codec, result};

impl Tables {
    pub(super) fn try_clone(&self) -> ResultOf<Self> {
        let mut executions = Vec::new();
        executions
            .try_reserve_exact(self.executions.len())
            .map_err(|_| StoreError::Limit)?;
        for record in &self.executions {
            let mut events = Vec::new();
            if record.retention.is_some() {
                events
                    .try_reserve_exact(record.events.len().max(2))
                    .map_err(|_| StoreError::Limit)?;
                events.extend_from_slice(&record.events);
            } else {
                events.clone_from(&record.events);
            }
            executions.push(Record {
                owner: record.owner.clone(),
                id: record.id.clone(),
                session: record.session.clone(),
                key: record.key.clone(),
                fingerprint: record.fingerprint.clone(),
                generation: record.generation,
                value: record.value.clone(),
                retention: record.retention.clone(),
                output: record.output.try_clone()?,
                events,
                native_bytes: record.native_bytes,
                native_count: record.native_count,
                admitted_unix_ms: record.admitted_unix_ms,
                observation_ack_pending: record.observation_ack_pending,
            });
        }
        Ok(Self {
            sessions: self.sessions.clone(),
            executions,
            tombstones: self.tombstones.clone(),
            scopes: self.scopes.clone(),
            result_limits: self.result_limits,
        })
    }

    pub(super) fn close_session(&mut self, owner: &Owner, session: &SessionId) -> ResultOf<()> {
        if self.executions.iter().any(|e| {
            &e.owner == owner
                && e.session.as_ref() == Some(session)
                && !matches!(e.value.state(), State::Terminal(_))
        }) {
            return Err(StoreError::Conflict);
        }
        let s = self
            .sessions
            .iter_mut()
            .find(|s| &s.owner == owner && &s.id == session)
            .ok_or(StoreError::Missing)?;
        s.open = false;
        for record in &mut self.executions {
            if &record.owner == owner && record.session.as_ref() == Some(session) {
                record.output = result::Slot::Vacant;
            }
        }
        self.tombstones
            .retain(|t| !(&t.owner == owner && t.session.as_ref() == Some(session)));
        Ok(())
    }

    pub(super) fn belongs_to_session_of(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        session: &SessionId,
    ) -> bool {
        self.contains(owner, session)
            && self.executions.iter().any(|record| {
                (&record.owner, &record.id, record.session.as_ref()) == (owner, id, Some(session))
            })
    }

    pub(super) fn admit_record(
        &mut self,
        owner: &Owner,
        request: &Submission,
    ) -> ResultOf<Admission> {
        if let Some(id) = self.receipt(owner, request)? {
            return Ok(Admission::Replay(id));
        }
        if self
            .executions
            .iter()
            .any(|e| &e.owner == owner && &e.id == request.execution())
        {
            return Err(StoreError::Conflict);
        }
        let output = self.reserve_result(owner, request.retention())?;
        if self.executions.len() >= MAX_EXECUTIONS && !self.reclaim_closed_terminal() {
            return Err(StoreError::Limit);
        }
        let mut events = Vec::new();
        if request.retention().is_some() {
            events.try_reserve_exact(2).map_err(|_| StoreError::Limit)?;
        }
        self.executions
            .try_reserve(1)
            .map_err(|_| StoreError::Limit)?;
        self.executions.push(Record {
            owner: owner.clone(),
            id: request.execution().clone(),
            session: request.session().cloned(),
            key: request.key().clone(),
            fingerprint: request.fingerprint().clone(),
            generation: request.generation(),
            value: Snapshot::admitted(),
            retention: request.retention().cloned(),
            output,
            events,
            native_bytes: 0,
            native_count: 0,
            admitted_unix_ms: result::unix_now_ms(),
            observation_ack_pending: request.requires_observation_ack(),
        });
        Ok(Admission::Fresh(request.execution().clone()))
    }

    pub(super) fn acknowledge_observations_record(
        &mut self,
        owner: &Owner,
        id: &ExecutionId,
    ) -> bool {
        let Some(record) = self
            .executions
            .iter_mut()
            .find(|e| &e.owner == owner && &e.id == id)
        else {
            return false;
        };
        if !record.observation_ack_pending {
            return false;
        }
        record.observation_ack_pending = false;
        true
    }

    pub(super) fn update_record<'a>(
        &mut self,
        owner: &Owner,
        id: &ExecutionId,
        decide: impl FnOnce(&Snapshot) -> ResultOf<Option<Change<'a>>>,
    ) -> ResultOf<(Snapshot, bool)> {
        let e = self
            .executions
            .iter_mut()
            .find(|e| &e.owner == owner && &e.id == id)
            .ok_or(StoreError::Missing)?;
        let Some(change) = decide(&e.value)? else {
            return Ok((e.value.clone(), false));
        };
        if matches!(
            change,
            Change::Observe(_) | Change::Settle(Outcome::Completed)
        ) && e.retention.is_some()
        {
            return Err(StoreError::Conflict);
        }
        let (change, bytes, count) = codec::prepare(e, change)?;
        let (next, event) = e.value.advance(change).map_err(|_| StoreError::Conflict)?;
        if let Some(event) = event {
            e.events.push((next.cursor(), event));
        }
        if matches!(next.state(), State::Terminal(_)) {
            e.output = result::Slot::Vacant;
        }
        e.value = next.clone();
        e.native_bytes = bytes;
        e.native_count = count;
        Ok((next, true))
    }

    pub(super) fn next_observation(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        after: Cursor,
    ) -> ResultOf<Option<(Cursor, Observation)>> {
        let e = self
            .executions
            .iter()
            .find(|e| &e.owner == owner && &e.id == id)
            .ok_or(StoreError::Missing)?;
        if after > e.value.cursor() {
            return Err(StoreError::Conflict);
        }
        if after == e.value.cursor() {
            return Ok(None);
        }
        let index = usize::try_from(after.get()).map_err(|_| StoreError::Corrupt)?;
        let event = e.events.get(index).ok_or(StoreError::Corrupt)?;
        if event.0.get().checked_sub(1) != Some(after.get()) {
            return Err(StoreError::Corrupt);
        }
        Ok(Some(event.clone()))
    }

    pub(super) fn pending_records(
        &self,
        owner: &Owner,
        bound: NonZeroUsize,
    ) -> ResultOf<Vec<(ExecutionId, Snapshot)>> {
        let mut pending = Vec::new();
        for e in self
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
    }
}
