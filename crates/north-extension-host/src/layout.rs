//! Instance sidecar layout and bounded host-managed files.

use crate::error::HostError;
use north_extension_api::ExtensionId;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Maximum main-configuration bytes accepted by extension decoding.
pub const CONFIG_LIMIT: u64 = 64 * 1024;
/// Maximum manifest bytes per extension.
pub const MANIFEST_LIMIT: u64 = 64 * 1024;
/// Maximum lockfile bytes.
pub const LOCKFILE_LIMIT: u64 = 1024 * 1024;
/// Maximum generated composition source bytes.
pub const GENERATED_LIMIT: u64 = 1024 * 1024;

/// The sidecar instance root derived from one configuration file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceRoot {
    config_path: PathBuf,
    root: PathBuf,
}

impl InstanceRoot {
    /// Derives the sidecar root for an absolute configuration path.
    ///
    /// # Errors
    /// Returns an error when the documented preconditions are not met.
    pub fn for_config(config_path: &Path) -> Result<Self, HostError> {
        if !config_path.is_absolute() {
            return Err(HostError::Config(crate::error::ConfigError::Format));
        }
        let mut name = config_path.as_os_str().to_os_string();
        name.push(".extensions");
        Ok(Self {
            config_path: config_path.to_path_buf(),
            root: PathBuf::from(name),
        })
    }

    /// The configuration file this root belongs to.
    #[must_use]
    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    /// The sidecar root directory.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Directory holding resolved Git source checkouts.
    #[must_use]
    pub fn sources(&self) -> PathBuf {
        self.root.join("sources")
    }

    /// Directory holding published composed-host artifacts.
    #[must_use]
    pub fn builds(&self) -> PathBuf {
        self.root.join("builds")
    }

    /// Directory holding staging material.
    #[must_use]
    pub fn staging(&self) -> PathBuf {
        self.root.join("staging")
    }

    /// Directory holding host synchronization locks.
    #[must_use]
    pub fn locks(&self) -> PathBuf {
        self.root.join("locks")
    }

    /// Directory holding persistent per-extension data.
    #[must_use]
    pub fn plugins(&self) -> PathBuf {
        self.root.join("plugins")
    }

    /// The lockfile path.
    #[must_use]
    pub fn lockfile(&self) -> PathBuf {
        self.root.join("extensions.lock")
    }

    /// The persistent directory of one canonical extension identity.
    #[must_use]
    pub fn extension_dir(&self, id: &ExtensionId) -> PathBuf {
        self.plugins().join(id.as_str())
    }

    /// Creates the managed directory layout with private permissions.
    ///
    /// # Errors
    /// Returns an error when the documented preconditions are not met.
    pub fn ensure_layout(&self) -> Result<(), HostError> {
        for dir in [
            self.root.clone(),
            self.sources(),
            self.builds(),
            self.staging(),
            self.locks(),
            self.plugins(),
        ] {
            create_private_dir(&dir)?;
        }
        Ok(())
    }

    /// Creates the persistent directory of one extension if absent.
    ///
    /// # Errors
    /// Returns an error when the documented preconditions are not met.
    pub fn ensure_extension_dir(&self, id: &ExtensionId) -> Result<PathBuf, HostError> {
        let dir = self.extension_dir(id);
        create_private_dir(&dir)?;
        Ok(dir)
    }
}

pub(crate) fn create_private_dir(dir: &Path) -> Result<(), HostError> {
    if dir
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err(HostError::Io);
    }
    fs::create_dir_all(dir).map_err(|_| HostError::Io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(|_| HostError::Io)?;
    }
    Ok(())
}

/// Ensures a path is a regular file and not a symbolic link.
///
/// # Errors
/// Returns an error when the path is missing, symbolic, or not a regular file.
pub fn ensure_regular_file(path: &Path) -> Result<(), HostError> {
    let metadata = fs::symlink_metadata(path).map_err(|_| HostError::Io)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(HostError::Io);
    }
    Ok(())
}

/// Reads a host-managed file, rejecting anything over its bound.
///
/// # Errors
/// Returns an error when the documented preconditions are not met.
pub fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, HostError> {
    ensure_regular_file(path)?;
    let file = File::open(path).map_err(|_| HostError::Io)?;
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| HostError::Io)?;
    let len = u64::try_from(bytes.len()).map_err(|_| HostError::Io)?;
    if len > limit {
        return Err(HostError::Io);
    }
    Ok(bytes)
}

/// Writes bytes atomically by creating, flushing and renaming one file.
///
/// # Errors
/// Returns an error when the documented preconditions are not met.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), HostError> {
    let parent = path.parent().ok_or(HostError::Io)?;
    let mut temp_name = path
        .file_name()
        .map(std::ffi::OsStr::to_os_string)
        .ok_or(HostError::Io)?;
    temp_name.push(format!(".tmp-{}", std::process::id()));
    let temp = parent.join(temp_name);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp).map_err(|_| HostError::Io)?;
    file.write_all(bytes).map_err(|_| HostError::Io)?;
    file.sync_all().map_err(|_| HostError::Io)?;
    drop(file);
    fs::rename(&temp, path).map_err(|_| {
        let _ = fs::remove_file(&temp);
        HostError::Io
    })?;
    if let Ok(dir) = File::open(parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}

/// Lowercase hex SHA-256 digest of bytes.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Lowercase hex SHA-256 digest of one file, read incrementally.
///
/// # Errors
/// Returns an error when the file cannot be read or exceeds its bound.
pub fn sha256_file(path: &Path, limit: u64) -> Result<String, HostError> {
    ensure_regular_file(path)?;
    let mut file = File::open(path).map_err(|_| HostError::Io)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    let mut total = 0_u64;
    loop {
        let read = file.read(&mut buffer).map_err(|_| HostError::Io)?;
        if read == 0 {
            break;
        }
        let chunk = u64::try_from(read).map_err(|_| HostError::Io)?;
        total = total.saturating_add(chunk);
        if total > limit {
            return Err(HostError::Io);
        }
        let filled = buffer.get(..read).ok_or(HostError::Io)?;
        hasher.update(filled);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    Ok(out)
}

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
