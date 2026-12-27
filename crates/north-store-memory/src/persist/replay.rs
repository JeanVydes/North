//! WAL frame replay and checkpoint loading onto [`super::super::Tables`].

use std::{
    fs::File,
    io::{BufRead, BufReader, ErrorKind},
    path::Path,
};

use north_runtime::{Cursor, ExecutionId, SessionId, StoreError};

use super::super::Tables;
use super::PersistenceError;
use super::codec::{FORMAT_VERSION, decode_obs, decode_slot, decode_snapshot};
use super::codec_tables::{decode_record, decode_session, decode_tables};
use super::wal::{CheckpointFile, WalFrame, WalOp, digest_hex};

pub(super) fn load_checkpoint(path: &Path, now_ms: u64) -> Result<(Tables, u64), PersistenceError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok((Tables::default(), 0)),
        Err(error) => return Err(PersistenceError::Io(error)),
    };
    let ckpt: CheckpointFile =
        serde_json::from_slice(&bytes).map_err(|_| PersistenceError::Corrupt)?;
    if ckpt.format_version != FORMAT_VERSION {
        return Err(PersistenceError::Corrupt);
    }
    let payload = serde_json::to_vec(&ckpt.tables).map_err(|_| PersistenceError::Corrupt)?;
    if ckpt.sha256 != digest_hex(b"north:memory:checkpoint", ckpt.seq, &payload) {
        return Err(PersistenceError::Corrupt);
    }
    let tables = decode_tables(&ckpt.tables, now_ms).map_err(|_| PersistenceError::Corrupt)?;
    Ok((tables, ckpt.seq))
}

pub(super) fn replay_wal(
    wal_path: &Path,
    checkpoint_seq: u64,
    tables: &mut Tables,
    now_ms: u64,
) -> Result<(u64, usize), PersistenceError> {
    let file = match File::open(wal_path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok((checkpoint_seq, 0)),
        Err(error) => return Err(PersistenceError::Io(error)),
    };
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    let mut next_seq = checkpoint_seq;
    let mut prev_pre_ckpt: Option<u64> = None;
    let mut wal_ops = 0usize;
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|_| PersistenceError::Corrupt)?;
        if read == 0 {
            break;
        }
        if !line.ends_with('\n') {
            return Err(PersistenceError::Corrupt);
        }
        let trimmed = line.trim_end_matches(['\n', '\r']);
        if trimmed.is_empty() {
            return Err(PersistenceError::Corrupt);
        }
        let frame: WalFrame =
            serde_json::from_str(trimmed).map_err(|_| PersistenceError::Corrupt)?;
        if frame.format_version != FORMAT_VERSION {
            return Err(PersistenceError::Corrupt);
        }
        let payload = serde_json::to_vec(&frame.op).map_err(|_| PersistenceError::Corrupt)?;
        if frame.sha256 != digest_hex(b"north:memory:wal", frame.seq, &payload) {
            return Err(PersistenceError::Corrupt);
        }
        // Skip pre-checkpoint frames left behind by a crash between rename and WAL truncate (B4-B-01).
        if frame.seq < checkpoint_seq {
            if prev_pre_ckpt.is_some_and(|prev| frame.seq <= prev) {
                return Err(PersistenceError::Corrupt);
            }
            prev_pre_ckpt = Some(frame.seq);
            continue;
        }
        if frame.seq != next_seq {
            return Err(PersistenceError::Corrupt);
        }
        apply_op(tables, &frame.op, now_ms)?;
        next_seq = next_seq.checked_add(1).ok_or(PersistenceError::Corrupt)?;
        wal_ops = wal_ops.saturating_add(1);
    }
    Ok((next_seq, wal_ops))
}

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
        WalOp::AcknowledgeObservations { owner, id } => {
            let owner = owner.to_domain().map_err(|_| PersistenceError::Corrupt)?;
            let exec = ExecutionId::new(id.clone()).map_err(|_| PersistenceError::Corrupt)?;
            let _ = tables.acknowledge_observations_record(&owner, &exec);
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
