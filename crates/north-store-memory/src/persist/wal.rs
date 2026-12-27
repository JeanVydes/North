//! SHA-256-checksummed write-ahead log and atomic checkpoint compaction.

use std::{
    fmt::Write as FmtWrite,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, ErrorKind, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::super::{Tables, result};
use super::PersistenceError;
use super::codec::{
    FORMAT_VERSION, PersistedObservation, PersistedOwner, PersistedSlot, PersistedSnapshot,
};
use super::codec_tables::{
    PersistedRecord, PersistedSession, PersistedTables, decode_tables, encode_tables,
};
use super::replay::apply_op;

pub(super) const CHECKPOINT_FILE: &str = "checkpoint.json";
pub(super) const CHECKPOINT_TMP: &str = "checkpoint.json.tmp";
pub(super) const WAL_FILE: &str = "wal.log";
const CHECKPOINT_INTERVAL: usize = 64;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum WalOp {
    Snapshot(Box<PersistedTables>),
    CreateSession(Box<PersistedSession>),
    RecordSessionAgent {
        owner: PersistedOwner,
        session: String,
        agent: String,
    },
    CloseSession {
        owner: PersistedOwner,
        session: String,
    },
    Admit(Box<PersistedRecord>),
    RecordChanged {
        owner: PersistedOwner,
        id: String,
        snapshot: PersistedSnapshot,
        output: PersistedSlot,
        appended_event: Option<(u64, PersistedObservation)>,
        native_bytes: usize,
        native_count: usize,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WalFrame {
    format_version: u32,
    seq: u64,
    sha256: String,
    op: WalOp,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckpointFile {
    format_version: u32,
    seq: u64,
    sha256: String,
    tables: PersistedTables,
}

fn digest_hex(label: &[u8], seq: u64, payload: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(label);
    hasher.update(FORMAT_VERSION.to_be_bytes());
    hasher.update(seq.to_be_bytes());
    hasher.update(payload);
    let bytes = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in bytes {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn sync_dir(dir: &Path) -> Result<(), PersistenceError> {
    File::open(dir)?.sync_all()?;
    Ok(())
}

pub(super) struct WalStorage {
    dir: PathBuf,
    wal: File,
    next_seq: u64,
    wal_ops: usize,
}

impl WalStorage {
    pub(super) fn open(dir: PathBuf) -> Result<(Self, Tables), PersistenceError> {
        let now_ms = result::unix_now_ms();
        let (mut tables, mut next_seq) = load_checkpoint(&dir.join(CHECKPOINT_FILE), now_ms)?;
        let wal_path = dir.join(WAL_FILE);
        let mut wal_ops = 0usize;
        if wal_path.exists() {
            let file = File::open(&wal_path)?;
            for line in BufReader::new(file).lines() {
                let line = line.map_err(|_| PersistenceError::Corrupt)?;
                if line.is_empty() {
                    continue;
                }
                let frame: WalFrame =
                    serde_json::from_str(&line).map_err(|_| PersistenceError::Corrupt)?;
                if frame.format_version != FORMAT_VERSION || frame.seq != next_seq {
                    return Err(PersistenceError::Corrupt);
                }
                let payload =
                    serde_json::to_vec(&frame.op).map_err(|_| PersistenceError::Corrupt)?;
                if frame.sha256 != digest_hex(b"north:memory:wal", frame.seq, &payload) {
                    return Err(PersistenceError::Corrupt);
                }
                apply_op(&mut tables, &frame.op, now_ms)?;
                next_seq = next_seq.checked_add(1).ok_or(PersistenceError::Corrupt)?;
                wal_ops = wal_ops.saturating_add(1);
            }
        }
        let wal = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&wal_path)?;
        Ok((
            Self {
                dir,
                wal,
                next_seq,
                wal_ops,
            },
            tables,
        ))
    }

    pub(super) fn commit_op(&mut self, op: WalOp, tables: &Tables) -> Result<(), PersistenceError> {
        let seq = self.next_seq;
        let payload = serde_json::to_vec(&op).map_err(|_| PersistenceError::Corrupt)?;
        let frame = WalFrame {
            format_version: FORMAT_VERSION,
            seq,
            sha256: digest_hex(b"north:memory:wal", seq, &payload),
            op,
        };
        let mut encoded = serde_json::to_vec(&frame).map_err(|_| PersistenceError::Corrupt)?;
        encoded.push(b'\n');
        self.wal.write_all(&encoded)?;
        self.wal.sync_all()?;
        self.next_seq = seq.checked_add(1).ok_or(PersistenceError::Corrupt)?;
        self.wal_ops = self.wal_ops.saturating_add(1);
        if self.wal_ops >= CHECKPOINT_INTERVAL {
            self.compact(tables)?;
        }
        Ok(())
    }

    fn compact(&mut self, tables: &Tables) -> Result<(), PersistenceError> {
        let raw = encode_tables(tables).map_err(|_| PersistenceError::Corrupt)?;
        let payload = serde_json::to_vec(&raw).map_err(|_| PersistenceError::Corrupt)?;
        let checkpoint = CheckpointFile {
            format_version: FORMAT_VERSION,
            seq: self.next_seq,
            sha256: digest_hex(b"north:memory:checkpoint", self.next_seq, &payload),
            tables: raw,
        };
        let encoded = serde_json::to_vec(&checkpoint).map_err(|_| PersistenceError::Corrupt)?;
        let tmp_path = self.dir.join(CHECKPOINT_TMP);
        let final_path = self.dir.join(CHECKPOINT_FILE);
        let mut tmp = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&tmp_path)?;
        tmp.write_all(&encoded)?;
        tmp.sync_all()?;
        drop(tmp);
        std::fs::rename(&tmp_path, &final_path)?;
        sync_dir(&self.dir)?;
        let wal_path = self.dir.join(WAL_FILE);
        File::create(&wal_path)?.sync_all()?;
        let truncated = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&wal_path)?;
        self.wal = truncated;
        self.wal_ops = 0;
        Ok(())
    }
}

fn load_checkpoint(path: &Path, now_ms: u64) -> Result<(Tables, u64), PersistenceError> {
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
