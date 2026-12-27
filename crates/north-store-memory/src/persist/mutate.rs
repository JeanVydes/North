//! Staged WAL-before-RAM mutation helpers for [`super::PersistentMemory`].

use north_runtime::{
    Admission, AdmissionGeneration, Change, EncodedResult, ExecutionId, Fingerprint, Owner,
    RequestKey, Revision, SessionId, Snapshot, StoreError, Stored, Submission,
};

use super::super::Tables;
use super::codec::{PersistedOwner, encode_obs, encode_slot, encode_snapshot};
use super::codec_tables::{encode_record, encode_session, encode_tables};
use super::replay::map_store_err;
use super::wal::WalOp;
use super::{PersistenceError, PersistentMemory, PersistentState, map_infallible};

pub(super) type Out<T> = Stored<T, PersistenceError>;

pub(super) fn commit_snapshot(state: &mut PersistentState, next: Tables) -> Out<()> {
    let raw = map_store_err(encode_tables(&next))?;
    state
        .wal
        .commit_op(WalOp::Snapshot(Box::new(raw)), &next)
        .map_err(StoreError::Backend)?;
    state.tables = next;
    Ok(())
}

impl PersistentMemory {
    pub(super) fn mutate_snapshot<T>(&self, apply: impl FnOnce(&mut Tables) -> Out<T>) -> Out<T> {
        let mut guard = self.lock()?;
        let mut next = map_infallible(guard.tables.try_clone())?;
        let output = apply(&mut next)?;
        commit_snapshot(&mut guard, next)?;
        Ok(output)
    }

    pub(super) fn record_changed_op(
        tables: &Tables,
        owner: &Owner,
        id: &ExecutionId,
        previous_len: usize,
    ) -> Out<WalOp> {
        let record = tables
            .executions
            .iter()
            .find(|r| &r.owner == owner && &r.id == id)
            .ok_or(StoreError::Corrupt)?;
        let appended_event = if record.events.len() > previous_len {
            let (cursor, obs) = record.events.last().ok_or(StoreError::Corrupt)?;
            Some((cursor.get(), map_store_err(encode_obs(obs))?))
        } else {
            None
        };
        Ok(WalOp::RecordChanged {
            owner: PersistedOwner::from_domain(owner),
            id: id.as_str().to_owned(),
            snapshot: map_store_err(encode_snapshot(&record.value))?,
            output: encode_slot(&record.output),
            appended_event,
            native_bytes: record.native_bytes,
            native_count: record.native_count,
        })
    }

    pub(super) fn create_session_op(
        &self,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        session: &SessionId,
        agent: Option<String>,
        generation: AdmissionGeneration,
    ) -> Out<SessionId> {
        let mut guard = self.lock()?;
        let before = guard.tables.sessions.len();
        let mut next = map_infallible(guard.tables.try_clone())?;
        let id = match agent {
            Some(agent) => map_infallible(next.create_with_agent_record(
                owner,
                key,
                fingerprint,
                session,
                agent,
                generation,
            ))?,
            None => map_infallible(next.create_in_generation_record(
                owner,
                key,
                fingerprint,
                session,
                generation,
            ))?,
        };
        if next.sessions.len() > before {
            let created = next.sessions.last().ok_or(StoreError::Corrupt)?;
            let op = WalOp::CreateSession(Box::new(encode_session(created)));
            guard
                .wal
                .commit_op(op, &next)
                .map_err(StoreError::Backend)?;
            guard.tables = next;
        }
        Ok(id)
    }

    pub(super) fn admit_op(&self, owner: &Owner, request: &Submission) -> Out<Admission> {
        let mut guard = self.lock()?;
        let prev_exec = guard.tables.executions.len();
        let prev_tomb = guard.tables.tombstones.len();
        let mut next = map_infallible(guard.tables.try_clone())?;
        let admission = map_infallible(next.admit_record(owner, request))?;
        if matches!(admission, Admission::Fresh(_)) {
            if next.tombstones.len() != prev_tomb || next.executions.len() <= prev_exec {
                commit_snapshot(&mut guard, next)?;
            } else {
                let record = next.executions.last().ok_or(StoreError::Corrupt)?;
                let op = WalOp::Admit(Box::new(map_store_err(encode_record(record))?));
                guard
                    .wal
                    .commit_op(op, &next)
                    .map_err(StoreError::Backend)?;
                guard.tables = next;
            }
        }
        Ok(admission)
    }

    pub(super) fn change_op(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        expected: Revision,
        change: Change<'_>,
    ) -> Out<Snapshot> {
        let mut guard = self.lock()?;
        let prev_len = guard
            .tables
            .executions
            .iter()
            .find(|r| &r.owner == owner && &r.id == id)
            .ok_or(StoreError::Missing)?
            .events
            .len();
        let mut next = map_infallible(guard.tables.try_clone())?;
        if let Change::CompleteRetained(body) = change {
            let staged_src = body.as_ref().ok_or(StoreError::Conflict)?;
            let mut staged = Some(
                EncodedResult::from_persisted(
                    staged_src.contract().clone(),
                    staged_src.bytes(),
                    staged_src.reservation(),
                )
                .ok_or(StoreError::Limit)?,
            );
            let snapshot =
                map_infallible(next.complete_result_record(owner, id, expected, &mut staged))?;
            let op = Self::record_changed_op(&next, owner, id, prev_len)?;
            guard
                .wal
                .commit_op(op, &next)
                .map_err(StoreError::Backend)?;
            let _ = body.take();
            guard.tables = next;
            return Ok(snapshot);
        }
        let (snapshot, changed) = map_infallible(next.update_record(owner, id, |current| {
            if current.revision() != expected {
                return Err(StoreError::Conflict);
            }
            Ok(Some(change))
        }))?;
        if changed {
            let op = Self::record_changed_op(&next, owner, id, prev_len)?;
            guard
                .wal
                .commit_op(op, &next)
                .map_err(StoreError::Backend)?;
            guard.tables = next;
        }
        Ok(snapshot)
    }

    pub(super) fn cancel_op(&self, owner: &Owner, id: &ExecutionId) -> Out<Snapshot> {
        let mut guard = self.lock()?;
        let prev_len = guard
            .tables
            .executions
            .iter()
            .find(|r| &r.owner == owner && &r.id == id)
            .ok_or(StoreError::Missing)?
            .events
            .len();
        let mut next = map_infallible(guard.tables.try_clone())?;
        let (snapshot, changed) = map_infallible(next.update_record(owner, id, |current| {
            Ok(matches!(
                current.state(),
                north_runtime::State::Admitted | north_runtime::State::Active
            )
            .then_some(Change::Cancel))
        }))?;
        if changed {
            let op = Self::record_changed_op(&next, owner, id, prev_len)?;
            guard
                .wal
                .commit_op(op, &next)
                .map_err(StoreError::Backend)?;
            guard.tables = next;
        }
        Ok(snapshot)
    }

    pub(super) fn record_session_agent_op(
        &self,
        owner: &Owner,
        session: &SessionId,
        agent: String,
    ) -> Out<()> {
        let mut guard = self.lock()?;
        let mut next = map_infallible(guard.tables.try_clone())?;
        map_infallible(next.record_session_agent_for(owner, session, agent.clone()))?;
        let op = WalOp::RecordSessionAgent {
            owner: PersistedOwner::from_domain(owner),
            session: session.as_str().to_owned(),
            agent,
        };
        guard
            .wal
            .commit_op(op, &next)
            .map_err(StoreError::Backend)?;
        guard.tables = next;
        Ok(())
    }

    pub(super) fn close_op(&self, owner: &Owner, session: &SessionId) -> Out<()> {
        let mut guard = self.lock()?;
        let mut next = map_infallible(guard.tables.try_clone())?;
        map_infallible(next.close_session(owner, session))?;
        let op = WalOp::CloseSession {
            owner: PersistedOwner::from_domain(owner),
            session: session.as_str().to_owned(),
        };
        guard
            .wal
            .commit_op(op, &next)
            .map_err(StoreError::Backend)?;
        guard.tables = next;
        Ok(())
    }
}
