//! WAL frame replay onto [`super::super::Tables`].

use north_runtime::{Cursor, ExecutionId, SessionId, StoreError};

use super::super::Tables;
use super::PersistenceError;
use super::codec::{decode_obs, decode_slot, decode_snapshot};
use super::codec_tables::{decode_record, decode_session, decode_tables};
use super::wal::WalOp;

pub(super) fn apply_op(
    tables: &mut Tables,
    op: &WalOp,
    now_ms: u64,
) -> Result<(), PersistenceError> {
    match op {
        WalOp::Snapshot(raw) => {
            *tables = decode_tables(raw, now_ms).map_err(|_| PersistenceError::Corrupt)?;
        }
        WalOp::CreateSession(raw) => {
            tables
                .sessions
                .push(decode_session(raw).map_err(|_| PersistenceError::Corrupt)?);
        }
        WalOp::RecordSessionAgent {
            owner,
            session,
            agent,
        } => {
            let owner = owner.to_domain().map_err(|_| PersistenceError::Corrupt)?;
            let sid = SessionId::new(session.clone()).map_err(|_| PersistenceError::Corrupt)?;
            tables
                .record_session_agent_for(&owner, &sid, agent.clone())
                .map_err(|_| PersistenceError::Corrupt)?;
        }
        WalOp::CloseSession { owner, session } => {
            let owner = owner.to_domain().map_err(|_| PersistenceError::Corrupt)?;
            let sid = SessionId::new(session.clone()).map_err(|_| PersistenceError::Corrupt)?;
            tables
                .close_session(&owner, &sid)
                .map_err(|_| PersistenceError::Corrupt)?;
        }
        WalOp::Admit(raw) => {
            tables
                .executions
                .push(decode_record(raw, now_ms).map_err(|_| PersistenceError::Corrupt)?);
        }
        WalOp::RecordChanged {
            owner,
            id,
            snapshot,
            output,
            appended_event,
            native_bytes,
            native_count,
        } => {
            let owner = owner.to_domain().map_err(|_| PersistenceError::Corrupt)?;
            let exec = ExecutionId::new(id.clone()).map_err(|_| PersistenceError::Corrupt)?;
            let record = tables
                .executions
                .iter_mut()
                .find(|r| r.owner == owner && r.id == exec)
                .ok_or(PersistenceError::Corrupt)?;
            let decoded_snapshot =
                decode_snapshot(snapshot).map_err(|_| PersistenceError::Corrupt)?;
            let decoded_slot = decode_slot(output, record.retention.as_ref(), now_ms)
                .map_err(|_| PersistenceError::Corrupt)?;
            if let Some((cursor, obs)) = appended_event {
                let decoded_obs = decode_obs(obs).map_err(|_| PersistenceError::Corrupt)?;
                record.events.push((Cursor::new(*cursor), decoded_obs));
            }
            record.value = decoded_snapshot;
            record.output = decoded_slot;
            record.native_bytes = *native_bytes;
            record.native_count = *native_count;
        }
    }
    Ok(())
}

pub(super) fn map_store_err<T>(
    result: Result<T, StoreError<()>>,
) -> Result<T, StoreError<PersistenceError>> {
    result.map_err(|error| match error {
        StoreError::Unsupported => StoreError::Unsupported,
        StoreError::Missing => StoreError::Missing,
        StoreError::Conflict => StoreError::Conflict,
        StoreError::Retired => StoreError::Retired,
        StoreError::Limit => StoreError::Limit,
        StoreError::Corrupt | StoreError::Backend(()) => StoreError::Corrupt,
    })
}
