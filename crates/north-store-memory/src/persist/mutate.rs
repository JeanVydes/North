//! Three-phase WAL-before-RAM mutation helpers for [`super::PersistentMemory`].

use north_runtime::{
    Admission, AdmissionGeneration, Change, EncodedResult, ExecutionId, Fingerprint, Owner,
    RequestKey, Revision, SessionId, Snapshot, State, StoreError, Stored, Submission,
};

use super::super::Tables;
use super::codec::{PersistedOwner, encode_obs, encode_slot, encode_snapshot};
use super::codec_tables::{encode_record, encode_session, encode_tables};
use super::replay::map_store_err;
use super::wal::WalOp;
use super::{PersistenceError, PersistentState, map_infallible};

pub(super) type Out<T> = Stored<T, PersistenceError>;

fn commit_three_phase(state: &mut PersistentState, op: WalOp, next: Tables) -> Out<()> {
    state.wal.append_durable(op).map_err(StoreError::Backend)?;
    state.tables = next;
    state.wal.maybe_compact(&state.tables);
    Ok(())
}

pub(super) fn commit_snapshot(state: &mut PersistentState, next: Tables) -> Out<()> {
    let raw = map_store_err(encode_tables(&next))?;
    commit_three_phase(state, WalOp::Snapshot(Box::new(raw)), next)
}

pub(super) fn mutate_snapshot<T>(
    state: &mut PersistentState,
    apply: impl FnOnce(&mut Tables) -> Out<T>,
) -> Out<T> {
    state.wal.ensure_healthy().map_err(StoreError::Backend)?;
    let mut next = map_infallible(state.tables.try_clone())?;
    let output = apply(&mut next)?;
    commit_snapshot(state, next)?;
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
    state: &mut PersistentState,
    owner: &Owner,
    key: &RequestKey,
    fingerprint: &Fingerprint,
    session: &SessionId,
    agent: Option<String>,
    generation: AdmissionGeneration,
) -> Out<SessionId> {
    state.wal.ensure_healthy().map_err(StoreError::Backend)?;
    let before = state.tables.sessions.len();
    let mut next = map_infallible(state.tables.try_clone())?;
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
        commit_three_phase(state, op, next)?;
    }
    Ok(id)
}

pub(super) fn admit_op(
    state: &mut PersistentState,
    owner: &Owner,
    request: &Submission,
) -> Out<Admission> {
    state.wal.ensure_healthy().map_err(StoreError::Backend)?;
    let prev_exec = state.tables.executions.len();
    let prev_tomb = state.tables.tombstones.len();
    let mut next = map_infallible(state.tables.try_clone())?;
    let admission = map_infallible(next.admit_record(owner, request))?;
    if matches!(admission, Admission::Fresh(_)) {
        if next.tombstones.len() != prev_tomb || next.executions.len() <= prev_exec {
            commit_snapshot(state, next)?;
        } else {
            let record = next.executions.last().ok_or(StoreError::Corrupt)?;
            let op = WalOp::Admit(Box::new(map_store_err(encode_record(record))?));
            commit_three_phase(state, op, next)?;
        }
    }
    Ok(admission)
}

pub(super) enum OwnedChange {
    Start,
    Observe(Box<norte_core::StreamEvent>),
    Cancel,
    Settle(north_runtime::Outcome),
    Recover,
    CompleteRetained(EncodedResult),
}

impl OwnedChange {
    pub(super) fn from_borrowed(change: Change<'_>) -> Out<Self> {
        Ok(match change {
            Change::Start => Self::Start,
            Change::Observe(event) => Self::Observe(event),
            Change::Cancel => Self::Cancel,
            Change::Settle(outcome) => Self::Settle(outcome),
            Change::Recover => Self::Recover,
            Change::CompleteRetained(body) => {
                let src = body.as_ref().ok_or(StoreError::Conflict)?;
                let copy = EncodedResult::from_persisted(
                    src.contract().clone(),
                    src.bytes(),
                    src.reservation(),
                )
                .ok_or(StoreError::Limit)?;
                Self::CompleteRetained(copy)
            }
        })
    }
}

pub(super) fn change_op(
    state: &mut PersistentState,
    owner: &Owner,
    id: &ExecutionId,
    expected: Revision,
    change: OwnedChange,
) -> Out<Snapshot> {
    state.wal.ensure_healthy().map_err(StoreError::Backend)?;
    let prev_len = state
        .tables
        .executions
        .iter()
        .find(|r| &r.owner == owner && &r.id == id)
        .ok_or(StoreError::Missing)?
        .events
        .len();
    let mut next = map_infallible(state.tables.try_clone())?;
    if let OwnedChange::CompleteRetained(value) = change {
        let mut staged = Some(value);
        let snapshot =
            map_infallible(next.complete_result_record(owner, id, expected, &mut staged))?;
        let op = record_changed_op(&next, owner, id, prev_len)?;
        commit_three_phase(state, op, next)?;
        return Ok(snapshot);
    }
    let change = match change {
        OwnedChange::Start => Change::Start,
        OwnedChange::Observe(event) => Change::Observe(event),
        OwnedChange::Cancel => Change::Cancel,
        OwnedChange::Settle(outcome) => Change::Settle(outcome),
        OwnedChange::Recover => Change::Recover,
        OwnedChange::CompleteRetained(_) => return Err(StoreError::Corrupt),
    };
    let (snapshot, changed) = map_infallible(next.update_record(owner, id, |current| {
        if current.revision() != expected {
            return Err(StoreError::Conflict);
        }
        Ok(Some(change))
    }))?;
    if changed {
        let op = record_changed_op(&next, owner, id, prev_len)?;
        commit_three_phase(state, op, next)?;
    }
    Ok(snapshot)
}

pub(super) fn cancel_op(
    state: &mut PersistentState,
    owner: &Owner,
    id: &ExecutionId,
) -> Out<Snapshot> {
    state.wal.ensure_healthy().map_err(StoreError::Backend)?;
    let prev_len = state
        .tables
        .executions
        .iter()
        .find(|r| &r.owner == owner && &r.id == id)
        .ok_or(StoreError::Missing)?
        .events
        .len();
    let mut next = map_infallible(state.tables.try_clone())?;
    let (snapshot, changed) = map_infallible(next.update_record(owner, id, |current| {
        Ok(matches!(current.state(), State::Admitted | State::Active).then_some(Change::Cancel))
    }))?;
    if changed {
        let op = record_changed_op(&next, owner, id, prev_len)?;
        commit_three_phase(state, op, next)?;
    }
    Ok(snapshot)
}

pub(super) fn record_session_agent_op(
    state: &mut PersistentState,
    owner: &Owner,
    session: &SessionId,
    agent: String,
) -> Out<()> {
    state.wal.ensure_healthy().map_err(StoreError::Backend)?;
    let mut next = map_infallible(state.tables.try_clone())?;
    map_infallible(next.record_session_agent_for(owner, session, agent.clone()))?;
    let op = WalOp::RecordSessionAgent {
        owner: PersistedOwner::from_domain(owner),
        session: session.as_str().to_owned(),
        agent,
    };
    commit_three_phase(state, op, next)
}

pub(super) fn close_op(state: &mut PersistentState, owner: &Owner, session: &SessionId) -> Out<()> {
    state.wal.ensure_healthy().map_err(StoreError::Backend)?;
    let mut next = map_infallible(state.tables.try_clone())?;
    map_infallible(next.close_session(owner, session))?;
    let op = WalOp::CloseSession {
        owner: PersistedOwner::from_domain(owner),
        session: session.as_str().to_owned(),
    };
    commit_three_phase(state, op, next)
}

pub(super) fn ack_observations_op(
    state: &mut PersistentState,
    owner: &Owner,
    id: &ExecutionId,
) -> Out<()> {
    state.wal.ensure_healthy().map_err(StoreError::Backend)?;
    let mut next = map_infallible(state.tables.try_clone())?;
    let changed = next.acknowledge_observations_record(owner, id);
    if changed {
        let op = WalOp::AcknowledgeObservations {
            owner: PersistedOwner::from_domain(owner),
            id: id.as_str().to_owned(),
        };
        commit_three_phase(state, op, next)?;
    }
    Ok(())
}
