//! SHA-256-checksummed write-ahead log and atomic checkpoint compaction.

use std::{
    fmt::Write as FmtWrite,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::super::{Tables, result};
use super::PersistenceError;
use super::codec::{
    FORMAT_VERSION, PersistedObservation, PersistedOwner, PersistedSlot, PersistedSnapshot,
};
use super::codec_tables::{PersistedRecord, PersistedSession, PersistedTables, encode_tables};
use super::replay::{load_checkpoint, replay_wal};

pub(super) const CHECKPOINT_FILE: &str = "checkpoint.json";
pub(super) const CHECKPOINT_TMP: &str = "checkpoint.json.tmp";
pub(super) const WAL_FILE: &str = "wal.log";
pub(super) const CHECKPOINT_INTERVAL: usize = 64;

#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub(super) enum FaultKind {
    WalSync,
    WalTruncate,
}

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
    AcknowledgeObservations {
        owner: PersistedOwner,
        id: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WalFrame {
    pub(super) format_version: u32,
    pub(super) seq: u64,
    pub(super) sha256: String,
    pub(super) op: WalOp,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CheckpointFile {
    pub(super) format_version: u32,
    pub(super) seq: u64,
    pub(super) sha256: String,
    pub(super) tables: PersistedTables,
}

pub(super) fn digest_hex(label: &[u8], seq: u64, payload: &[u8]) -> String {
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
    poisoned: bool,
    #[cfg(test)]
    fault: Option<FaultKind>,
}

impl WalStorage {
    pub(super) fn open(dir: PathBuf) -> Result<(Self, Tables), PersistenceError> {
        let now_ms = result::unix_now_ms();
        let (mut tables, checkpoint_seq) = load_checkpoint(&dir.join(CHECKPOINT_FILE), now_ms)?;
        let wal_path = dir.join(WAL_FILE);
        let (next_seq, wal_ops) = replay_wal(&wal_path, checkpoint_seq, &mut tables, now_ms)?;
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
                poisoned: false,
                #[cfg(test)]
                fault: None,
            },
            tables,
        ))
    }

    pub(super) fn ensure_healthy(&self) -> Result<(), PersistenceError> {
        if self.poisoned {
            Err(PersistenceError::Poisoned)
        } else {
            Ok(())
        }
    }

    #[cfg(test)]
    pub(super) fn set_fault(&mut self, fault: Option<FaultKind>) {
        self.fault = fault;
    }

    #[cfg(test)]
    pub(super) fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    #[cfg(test)]
    pub(super) fn set_next_seq(&mut self, seq: u64) {
        self.next_seq = seq;
    }

    /// Phase 1 (encode + bounds check) + Phase 2 (poison-before-write/sync).
    /// On any write or sync failure the writer remains poisoned so callers
    /// cannot proceed on stale in-memory state until reopened and reconciled.
    pub(super) fn append_durable(&mut self, op: WalOp) -> Result<(), PersistenceError> {
        self.ensure_healthy()?;
        let seq = self.next_seq;
        let next_seq = seq.checked_add(1).ok_or(PersistenceError::Corrupt)?;
        let payload = serde_json::to_vec(&op).map_err(|_| PersistenceError::Corrupt)?;
        let frame = WalFrame {
            format_version: FORMAT_VERSION,
            seq,
            sha256: digest_hex(b"north:memory:wal", seq, &payload),
            op,
        };
        let mut encoded = serde_json::to_vec(&frame).map_err(|_| PersistenceError::Corrupt)?;
        encoded.push(b'\n');

        self.poisoned = true;
        self.wal.write_all(&encoded)?;
        #[cfg(test)]
        if matches!(self.fault.take(), Some(FaultKind::WalSync)) {
            return Err(PersistenceError::Io(std::io::Error::other(
                "injected WAL sync failure",
            )));
        }
        self.wal.sync_all()?;
        self.poisoned = false;
        self.next_seq = next_seq;
        self.wal_ops = self.wal_ops.saturating_add(1);
        Ok(())
    }

    /// Phase 3 (best-effort AFTER RAM commit). Checkpoint write/rename errors
    /// leave WAL and RAM consistent without poisoning. WAL truncation failures
    /// poison future appends while keeping this already-committed mutation.
    pub(super) fn maybe_compact(&mut self, tables: &Tables) {
        if self.poisoned || self.wal_ops < CHECKPOINT_INTERVAL {
            return;
        }
        let Ok(raw) = encode_tables(tables) else {
            return;
        };
        let Ok(payload) = serde_json::to_vec(&raw) else {
            return;
        };
        let checkpoint = CheckpointFile {
            format_version: FORMAT_VERSION,
            seq: self.next_seq,
            sha256: digest_hex(b"north:memory:checkpoint", self.next_seq, &payload),
            tables: raw,
        };
        let Ok(encoded) = serde_json::to_vec(&checkpoint) else {
            return;
        };
        let tmp_path = self.dir.join(CHECKPOINT_TMP);
        let final_path = self.dir.join(CHECKPOINT_FILE);
        let staged = (|| -> Result<(), PersistenceError> {
            let mut tmp = File::create(&tmp_path)?;
            tmp.write_all(&encoded)?;
            tmp.sync_all()?;
            drop(tmp);
            fs::rename(&tmp_path, &final_path)?;
            sync_dir(&self.dir)?;
            Ok(())
        })();
        if staged.is_err() {
            let _ = fs::remove_file(&tmp_path);
            return;
        }
        if self.truncate_wal().is_err() {
            self.poisoned = true;
        }
    }

    fn truncate_wal(&mut self) -> Result<(), PersistenceError> {
        #[cfg(test)]
        if matches!(self.fault.take(), Some(FaultKind::WalTruncate)) {
            return Err(PersistenceError::Io(std::io::Error::other(
                "injected WAL truncate failure",
            )));
        }
        let wal_path = self.dir.join(WAL_FILE);
        File::create(&wal_path)?.sync_all()?;
        self.wal = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&wal_path)?;
        self.wal_ops = 0;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequence_exhaustion_fails_before_any_durable_write() -> Result<(), Box<dyn std::error::Error>>
    {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("wal-seq-max-{}-{nanos}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;
        let (mut wal, _) = WalStorage::open(dir.clone())?;
        let wal_path = dir.join(WAL_FILE);
        let before = fs::metadata(&wal_path)?.len();
        wal.set_next_seq(u64::MAX);
        let err = wal.append_durable(WalOp::CloseSession {
            owner: PersistedOwner {
                principal: "p".into(),
                scope: "s".into(),
            },
            session: "sess-max".into(),
        });
        assert!(matches!(err, Err(PersistenceError::Corrupt)));
        assert!(!wal.is_poisoned());
        assert_eq!(fs::metadata(&wal_path)?.len(), before);
        drop(wal);
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
}
