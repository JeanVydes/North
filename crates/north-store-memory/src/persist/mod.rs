//! Local persistent WAL-and-checkpoint profile of the Memory storage backend.

mod codec;
mod codec_tables;
mod mutate;
mod replay;
mod store;
mod wal;
mod worker;

use std::{
    convert::Infallible,
    fs::{File, OpenOptions, TryLockError},
    path::Path,
    sync::Arc,
};

use north_runtime::{StoreError, Stored};

use super::{ResultLimits, Tables};
use wal::WalStorage;
use worker::{DispatchFuture, Worker};

const LOCK_FILE: &str = "memory.lock";

/// Declares whether a store instance preserves state across process restarts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Durability {
    /// Receipts and observations exist only for the lifetime of this process.
    Volatile,
    /// Committed mutations are synced to a local checksummed WAL and checkpoint.
    Persistent,
}

/// Typed operational failure returned by [`PersistentMemory`].
#[derive(Debug, thiserror::Error)]
pub enum PersistenceError {
    /// Underlying filesystem error.
    #[error("persistence I/O failed: {0}")]
    Io(#[from] std::io::Error),
    /// Another handle or process already holds the directory lock.
    #[error("persistent memory directory is locked")]
    Locked,
    /// Checksum, format version, sequence continuity, or record invariant failed.
    #[error("persistent memory state is corrupt")]
    Corrupt,
    /// Target path does not exist or is not a directory.
    #[error("persistent memory path must be an existing directory")]
    InvalidDirectory,
    /// Invalid retained-result budget configuration.
    #[error("invalid retained-result limits")]
    InvalidLimits,
    /// Writer was poisoned by an ambiguous WAL write, sync, or truncation failure.
    #[error("persistent memory writer poisoned after ambiguous I/O; reopen to reconcile")]
    Poisoned,
    /// Dedicated background I/O worker is no longer running.
    #[error("persistent memory I/O worker stopped")]
    WorkerStopped,
}

struct PersistentState {
    _lock: File,
    wal: WalStorage,
    tables: Tables,
}

/// Optional local persistent WAL+checkpoint implementation reusing `Tables`.
///
/// Acquires an exclusive advisory lock on `memory.lock`, isolates all blocking
/// filesystem I/O onto a dedicated OS worker thread, validates SHA-256 checksums
/// and format version on open, syncs every committed mutation to `wal.log`
/// before updating RAM, poisons the writer on ambiguous I/O failures, and
/// compacts atomically into `checkpoint.json`.
pub struct PersistentMemory {
    worker: Arc<Worker>,
    has_result_limits: bool,
}

impl Drop for PersistentMemory {
    fn drop(&mut self) {
        self.worker.shutdown();
    }
}

impl PersistentMemory {
    /// Opens or initializes a persistent Memory store inside an existing directory.
    ///
    /// # Errors
    /// Returns [`PersistenceError::InvalidDirectory`] when `dir` is not a directory,
    /// [`PersistenceError::Locked`] if another owner holds the lock, or
    /// [`PersistenceError::Corrupt`] on bad checksums, truncated WAL frames, or
    /// unsupported format versions without deleting or rewriting files.
    pub fn open(
        dir: impl AsRef<Path>,
        limits: Option<ResultLimits>,
    ) -> Result<Self, PersistenceError> {
        let dir = dir.as_ref();
        if !dir.is_dir() {
            return Err(PersistenceError::InvalidDirectory);
        }
        let lock_file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(dir.join(LOCK_FILE))?;
        match lock_file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(PersistenceError::Locked),
            Err(TryLockError::Error(error)) => return Err(PersistenceError::Io(error)),
        }
        let (wal, mut tables) = WalStorage::open(dir.to_path_buf())?;
        let has_result_limits = limits.is_some();
        tables.result_limits = limits;
        let worker = Worker::spawn(PersistentState {
            _lock: lock_file,
            wal,
            tables,
        })?;
        Ok(Self {
            worker,
            has_result_limits,
        })
    }

    /// Declares this adapter's durability guarantee.
    #[must_use]
    pub const fn durability(&self) -> Durability {
        Durability::Persistent
    }

    fn dispatch<T: Send + 'static>(
        &self,
        op: impl FnOnce(&mut PersistentState) -> Stored<T, PersistenceError> + Send + 'static,
    ) -> DispatchFuture<T> {
        DispatchFuture::new(Arc::clone(&self.worker), op)
    }

    fn read_state<T: Send + 'static>(
        &self,
        op: impl FnOnce(&mut Tables) -> Stored<T, PersistenceError> + Send + 'static,
    ) -> DispatchFuture<T> {
        self.dispatch(move |state| {
            state.wal.ensure_healthy().map_err(StoreError::Backend)?;
            op(&mut state.tables)
        })
    }
}

pub(super) fn map_infallible<T>(result: Stored<T, Infallible>) -> Stored<T, PersistenceError> {
    result.map_err(|error| match error {
        StoreError::Unsupported => StoreError::Unsupported,
        StoreError::Missing => StoreError::Missing,
        StoreError::Conflict => StoreError::Conflict,
        StoreError::Retired => StoreError::Retired,
        StoreError::Limit => StoreError::Limit,
        StoreError::Corrupt => StoreError::Corrupt,
        StoreError::Backend(never) => match never {},
    })
}

#[cfg(test)]
#[path = "../../tests/private/persist_faults.rs"]
mod fault_tests;
