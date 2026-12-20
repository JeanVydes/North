//! Instance sidecar layout and bounded host-managed files.

use crate::error::HostError;
use north_extension_api::ExtensionId;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write;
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

fn create_private_dir(dir: &Path) -> Result<(), HostError> {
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

/// Reads a host-managed file, rejecting anything over its bound.
///
/// # Errors
/// Returns an error when the documented preconditions are not met.
pub fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, HostError> {
    let metadata = fs::metadata(path).map_err(|_| HostError::Io)?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(HostError::Io);
    }
    let bytes = fs::read(path).map_err(|_| HostError::Io)?;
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
    temp_name.push(".tmp");
    let temp = parent.join(temp_name);
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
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
    })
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

/// Lowercase hex SHA-256 digest of one file, read in bounded form.
///
/// # Errors
/// Returns an error when the documented preconditions are not met.
pub fn sha256_file(path: &Path, limit: u64) -> Result<String, HostError> {
    let bytes = read_bounded(path, limit)?;
    Ok(sha256_hex(&bytes))
}

/// An exclusive synchronization lock held for one publication.
pub struct SyncLock {
    path: PathBuf,
}

impl SyncLock {
    /// Acquires the instance synchronization lock or fails as in progress.
    ///
    /// # Errors
    /// Returns an error when the documented preconditions are not met.
    pub fn acquire(root: &InstanceRoot) -> Result<Self, HostError> {
        let path = root.locks().join("sync.lock");
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(mut file) => {
                file.write_all(b"north-extension-sync\n")
                    .map_err(|_| HostError::Io)?;
                Ok(Self { path })
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                Err(HostError::SyncInProgress)
            }
            Err(_) => Err(HostError::Io),
        }
    }

    /// The lock file path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for SyncLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
