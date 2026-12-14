//! Typed daemon configuration and checks for the local trust boundary.

use north_runtime::{Owner, PrincipalId, ScopeId};
use serde::Deserialize;
use std::{
    fs::{self, File},
    io::{self, Read},
    net::SocketAddr,
    num::NonZeroUsize,
    path::{Component, Path, PathBuf},
};
use thiserror::Error;

use crate::provider::ProviderConfig;

const CONFIG_LIMIT: u64 = 64 * 1024;

#[derive(Debug, Error)]
pub(crate) enum ConfigError {
    #[error("configuration I/O failed")]
    Io(#[from] io::Error),
    #[error("expected a bounded typed configuration")]
    Format(#[from] serde_json::Error),
    #[error("binding, owner or resource limit is invalid")]
    Invalid,
    #[error("the database needs a private absolute directory")]
    Directory,
    #[error("set NORTH_DAEMON_TOKEN to an independent credential")]
    Credential,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum StorageBackend {
    #[default]
    LegacySqlite,
    SeaormSqlite,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    listen: SocketAddr,
    database: PathBuf,
    #[serde(default)]
    storage_backend: StorageBackend,
    principal: String,
    scope: String,
    parallelism: NonZeroUsize,
    recovery_bound: NonZeroUsize,
    provider: ProviderConfig,
}

pub(crate) struct RuntimeSettings {
    pub(crate) listen: SocketAddr,
    pub(crate) bearer: String,
    pub(crate) owner: Owner,
    pub(crate) parallelism: NonZeroUsize,
    pub(crate) recovery_bound: NonZeroUsize,
}

pub(crate) struct Instance {
    pub(crate) runtime: RuntimeSettings,
    pub(crate) database: PathBuf,
    pub(crate) storage_backend: StorageBackend,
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
        if !config.listen.ip().is_loopback()
            || config.parallelism.get() > 32
            || config.recovery_bound.get() > 1024
            || config.recovery_bound < config.parallelism
        {
            return Err(ConfigError::Invalid);
        }
        let database = checked_store_path(&config.database)?;
        let principal = PrincipalId::new(config.principal).map_err(|_| ConfigError::Invalid)?;
        let scope = ScopeId::new(config.scope).map_err(|_| ConfigError::Invalid)?;
        let bearer = std::env::var("NORTH_DAEMON_TOKEN").map_err(|_| ConfigError::Credential)?;
        if bearer.len() < 32
            || bearer.len() > 256
            || !bearer.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(ConfigError::Credential);
        }
        Ok(Self {
            runtime: RuntimeSettings {
                listen: config.listen,
                bearer,
                owner: Owner::new(principal, scope),
                parallelism: config.parallelism,
                recovery_bound: config.recovery_bound,
            },
            database,
            storage_backend: config.storage_backend,
            provider: config.provider,
        })
    }
}

fn checked_store_path(path: &Path) -> Result<PathBuf, ConfigError> {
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
