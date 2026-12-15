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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    listen: SocketAddr,
    database: PathBuf,
    principal: String,
    scope: String,
    parallelism: NonZeroUsize,
    recovery_bound: NonZeroUsize,
    provider: ProviderConfig,
}

/// Owner and resource limits for a loopback server.
pub struct RuntimeSettings {
    /// Independent opaque bearer, 32 to 256 visible ASCII bytes.
    pub bearer: String,
    /// Sole authenticated owner.
    pub owner: Owner,
    /// Maximum concurrent executions, at most 32.
    pub parallelism: NonZeroUsize,
    /// Maximum recovery set, between parallelism and 1024.
    pub recovery_bound: NonZeroUsize,
}

impl RuntimeSettings {
    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        if self.parallelism.get() > 32
            || self.recovery_bound.get() > 1024
            || self.recovery_bound < self.parallelism
        {
            return Err(ConfigError::Invalid);
        }
        if !(32..=256).contains(&self.bearer.len())
            || !self.bearer.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(ConfigError::Credential);
        }
        Ok(())
    }
}

pub(crate) struct Instance {
    pub(crate) listen: SocketAddr,
    pub(crate) runtime: RuntimeSettings,
    pub(crate) database: PathBuf,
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
        if !config.listen.ip().is_loopback() {
            return Err(ConfigError::Invalid);
        }
        let database = checked_store_path(&config.database)?;
        let principal = PrincipalId::new(config.principal).map_err(|_| ConfigError::Invalid)?;
        let scope = ScopeId::new(config.scope).map_err(|_| ConfigError::Invalid)?;
        let bearer = std::env::var("NORTH_DAEMON_TOKEN").map_err(|_| ConfigError::Credential)?;
        let runtime = RuntimeSettings {
            bearer,
            owner: Owner::new(principal, scope),
            parallelism: config.parallelism,
            recovery_bound: config.recovery_bound,
        };
        runtime.validate()?;
        Ok(Self {
            listen: config.listen,
            runtime,
            database,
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
