//! The exclusive instance synchronization lock.

use crate::error::HostError;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

use crate::layout::InstanceRoot;

/// An exclusive synchronization lock held for one publication.
///
/// The lock is the operating-system lock on the owned file handle:
/// dropping the handle releases it, and process death (including SIGKILL)
/// releases it automatically. The lock file itself is never unlinked while
/// it may be in use, and a surviving file never blocks later acquisition.
pub struct SyncLock {
    path: PathBuf,
    _file: File,
}

impl SyncLock {
    /// Longest bounded retry window for a transient inherited lock.
    ///
    /// A concurrently forked child briefly shares the process's open file
    /// descriptions until it execs, which can surface as a transient
    /// `WouldBlock`. A genuine concurrent synchronization keeps the lock
    /// beyond this window and still receives the busy error.
    const RETRY_BOUND: std::time::Duration = std::time::Duration::from_millis(200);

    /// Acquires the instance synchronization lock or fails as in progress.
    ///
    /// # Errors
    /// Returns `SyncInProgress` when another process holds the lock.
    pub fn acquire(root: &InstanceRoot) -> Result<Self, HostError> {
        let path = root.locks().join("sync.lock");
        let mut options = OpenOptions::new();
        options.write(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&path).map_err(|_| HostError::Io)?;
        let started = std::time::Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { path, _file: file }),
                Err(std::fs::TryLockError::WouldBlock) => {
                    if started.elapsed() >= Self::RETRY_BOUND {
                        return Err(HostError::SyncInProgress);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(_) => return Err(HostError::Io),
            }
        }
    }

    /// The lock file path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}
