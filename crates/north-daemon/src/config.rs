//! Typed daemon configuration and checks for the local trust boundary.

use north_runtime::Owner;
use std::{net::SocketAddr, num::NonZeroUsize};
use thiserror::Error;

use {
    crate::provider::ProviderConfig,
    north_runtime::{PrincipalId, ScopeId},
    serde::Deserialize,
    std::{
        fs::File,
        io::{self, Read},
        path::{Path, PathBuf},
    },
};

const CONFIG_LIMIT: u64 = 64 * 1024;

#[derive(Debug, Error)]
pub(crate) enum ConfigError {
    #[error("configuration I/O failed")]
    Io(#[from] io::Error),
    #[error("expected a bounded typed configuration")]
    Format(#[from] serde_json::Error),
    #[error("binding, owner or resource limit is invalid")]
    Invalid,
    #[cfg(feature = "stock-sqlite")]
    #[error("the database needs a private absolute directory")]
    Directory,
    #[error("set NORTH_DAEMON_TOKEN to an independent credential")]
    Credential,
    #[cfg(not(feature = "stock-sqlite"))]
    #[error("SQLite persistence requires stock-sqlite")]
    PersistenceUnavailable,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    listen: SocketAddr,
    #[serde(default, deserialize_with = "database_path")]
    database: Option<PathBuf>,
    principal: String,
    scope: String,
    parallelism: NonZeroUsize,
    recovery_bound: NonZeroUsize,
    provider: ProviderConfig,
}

/// Host-owned settings for one loopback daemon and one authenticated owner.
pub struct RuntimeSettings {
    /// Loopback socket address.
    pub listen: SocketAddr,
    /// Independent 32–256 byte visible ASCII credential.
    pub bearer: String,
    /// Scope for all authenticated connections to this instance.
    pub owner: Owner,
    /// Per-class concurrency ceiling (at most 32).
    pub parallelism: NonZeroUsize,
    /// Maximum recovery count, at least parallelism and at most 1024.
    pub recovery_bound: NonZeroUsize,
}

impl RuntimeSettings {
    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        if !self.listen.ip().is_loopback()
            || self.parallelism.get() > 32
            || self.recovery_bound.get() > 1024
            || self.recovery_bound < self.parallelism
        {
            return Err(ConfigError::Invalid);
        }
        if self.bearer.len() < 32
            || self.bearer.len() > 256
            || !self.bearer.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(ConfigError::Credential);
        }
        Ok(())
    }
}

pub(crate) struct Instance {
    pub(crate) runtime: RuntimeSettings,
    #[cfg(feature = "stock-sqlite")]
    pub(crate) database: Option<PathBuf>,
    pub(crate) provider: ProviderConfig,
}

impl Instance {
    pub(crate) fn load(path: &Path) -> Result<Self, ConfigError> {
        let mut bytes = Vec::new();
        let mut reader = File::open(path)?.take(CONFIG_LIMIT.saturating_add(1));
        let read = reader.read_to_end(&mut bytes)?;
        if u64::try_from(read).map_err(|_| ConfigError::Invalid)? > CONFIG_LIMIT {
            return Err(ConfigError::Invalid);
        }
        let config: Settings = serde_json::from_slice(&bytes)?;
        #[cfg(not(feature = "stock-sqlite"))]
        if config.database.is_some() {
            return Err(ConfigError::PersistenceUnavailable);
        }
        #[cfg(feature = "stock-sqlite")]
        let database = config
            .database
            .as_deref()
            .map(checked_store_path)
            .transpose()?;
        let principal = PrincipalId::new(config.principal).map_err(|_| ConfigError::Invalid)?;
        let scope = ScopeId::new(config.scope).map_err(|_| ConfigError::Invalid)?;
        let bearer = std::env::var("NORTH_DAEMON_TOKEN").map_err(|_| ConfigError::Credential)?;
        let runtime = RuntimeSettings {
            listen: config.listen,
            bearer,
            owner: Owner::new(principal, scope),
            parallelism: config.parallelism,
            recovery_bound: config.recovery_bound,
        };
        runtime.validate()?;
        Ok(Self {
            runtime,
            #[cfg(feature = "stock-sqlite")]
            database,
            provider: config.provider,
        })
    }
}

fn database_path<'de, D: serde::Deserializer<'de>>(
    decoder: D,
) -> Result<Option<PathBuf>, D::Error> {
    PathBuf::deserialize(decoder).map(Some)
}

#[cfg(feature = "stock-sqlite")]
fn checked_store_path(path: &Path) -> Result<PathBuf, ConfigError> {
    use std::{fs, path::Component};
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(ConfigError::Directory);
    }
    let parent = path.parent().ok_or(ConfigError::Directory)?;
    if parent.canonicalize()? != parent {
        return Err(ConfigError::Directory);
    }
    let metadata = fs::symlink_metadata(parent)?;
    if !metadata.is_dir() {
        return Err(ConfigError::Directory);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(ConfigError::Directory);
        }
    }
    Ok(parent.join(path.file_name().ok_or(ConfigError::Directory)?))
}
