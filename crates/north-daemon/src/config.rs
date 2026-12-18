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
        io::Read,
        path::{Path, PathBuf},
    },
};

const CONFIG_LIMIT: u64 = 64 * 1024;

#[derive(Debug, Error)]
pub(crate) enum ConfigError {
    #[error("configuration I/O failed")]
    Io,
    #[error("invalid RAEP limits: {0}")]
    Protocol(#[from] raep_server::ConfigError),
    #[error("expected a bounded typed configuration")]
    Format,
    #[error("binding, owner or resource limit is invalid")]
    Invalid,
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
    daemon: DaemonSettings,
    supervisor: SupervisorSettings,
    #[serde(default)]
    raep: crate::wire::Limits,
    provider: Option<ProviderConfig>,
    #[serde(default)]
    storage: StorageSettings,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DaemonSettings {
    text: Option<TextService>,
    listen: SocketAddr,
    principal: String,
    scope: String,
}

/// One explicitly installed stock text operation. Other host behaviors are not inferred.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TextService {
    pub(crate) binding: String,
    pub(crate) descriptor: raep_types::AgentDescriptor,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SupervisorSettings {
    parallelism: NonZeroUsize,
    recovery_bound: NonZeroUsize,
}

#[derive(Deserialize)]
#[serde(tag = "backend", rename_all = "lowercase", deny_unknown_fields)]
enum StorageSettings {
    Memory {},
    Sqlite { path: PathBuf },
}

impl Default for StorageSettings {
    fn default() -> Self {
        Self::Memory {}
    }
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
    pub(crate) protocol: raep_server::ServerConfig,
    #[cfg(feature = "stock-sqlite")]
    pub(crate) database: Option<PathBuf>,
    pub(crate) provider: Option<ProviderConfig>,
    pub(crate) text: Option<TextService>,
}

impl Instance {
    pub(crate) fn load(path: &Path) -> Result<Self, ConfigError> {
        let Settings {
            daemon,
            supervisor,
            raep,
            provider,
            storage,
        } = read_settings(File::open(path).map_err(|_| ConfigError::Io)?)?;
        let protocol = raep.resolve()?;
        #[cfg(not(feature = "stock-sqlite"))]
        if let StorageSettings::Sqlite { path } = storage {
            validate_absolute_path(&path)?;
            return Err(ConfigError::PersistenceUnavailable);
        }
        #[cfg(feature = "stock-sqlite")]
        let database = match storage {
            StorageSettings::Memory { .. } => None,
            StorageSettings::Sqlite { path } => Some(checked_store_path(&path)?),
        };
        let principal = PrincipalId::new(daemon.principal).map_err(|_| ConfigError::Invalid)?;
        let scope = ScopeId::new(daemon.scope).map_err(|_| ConfigError::Invalid)?;
        let bearer = std::env::var("NORTH_DAEMON_TOKEN").map_err(|_| ConfigError::Credential)?;
        let runtime = RuntimeSettings {
            listen: daemon.listen,
            bearer,
            owner: Owner::new(principal, scope),
            parallelism: supervisor.parallelism,
            recovery_bound: supervisor.recovery_bound,
        };
        runtime.validate()?;
        if let Some(text) = &daemon.text
            && (text.binding.is_empty() || !text.descriptor.resources.is_empty())
        {
            return Err(ConfigError::Invalid);
        }
        Ok(Self {
            runtime,
            protocol,
            #[cfg(feature = "stock-sqlite")]
            database,
            provider,
            text: daemon.text,
        })
    }
}

fn read_settings(reader: impl Read) -> Result<Settings, ConfigError> {
    let mut bytes = Vec::new();
    let read = reader
        .take(CONFIG_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ConfigError::Io)?;
    if u64::try_from(read).map_err(|_| ConfigError::Format)? > CONFIG_LIMIT {
        return Err(ConfigError::Format);
    }
    let input = std::str::from_utf8(&bytes).map_err(|_| ConfigError::Format)?;
    toml::from_str(input).map_err(|_| ConfigError::Format)
}

fn validate_absolute_path(path: &Path) -> Result<(), ConfigError> {
    use std::path::Component;
    if !path.is_absolute()
        || path.file_name().is_none()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(ConfigError::Directory);
    }
    Ok(())
}

#[cfg(feature = "stock-sqlite")]
fn checked_store_path(path: &Path) -> Result<PathBuf, ConfigError> {
    use std::fs;
    validate_absolute_path(path)?;
    let parent = path.parent().ok_or(ConfigError::Directory)?;
    if parent.canonicalize().map_err(|_| ConfigError::Io)? != parent {
        return Err(ConfigError::Directory);
    }
    let metadata = fs::symlink_metadata(parent).map_err(|_| ConfigError::Io)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL: &str = r#"
[daemon]
listen = "127.0.0.1:0"
principal = "fixture"
scope = "fixture"

[supervisor]
parallelism = 1
recovery_bound = 8

"#;

    #[test]
    fn storage_is_optional_and_has_strict_variants() -> Result<(), ConfigError> {
        let settings = read_settings(MINIMAL.as_bytes())?;
        assert!(matches!(settings.storage, StorageSettings::Memory {}));
        let explicit = format!("{MINIMAL}\n[storage]\nbackend = \"memory\"\n");
        assert!(matches!(
            read_settings(explicit.as_bytes())?.storage,
            StorageSettings::Memory {}
        ));
        let sqlite =
            format!("{MINIMAL}\n[storage]\nbackend = \"sqlite\"\npath = \"/example/db\"\n");
        assert!(matches!(
            read_settings(sqlite.as_bytes())?.storage,
            StorageSettings::Sqlite { path }
                if path == Path::new("/example/db") && validate_absolute_path(&path).is_ok()
        ));
        Ok(())
    }

    #[test]
    fn reject_invalid_toml_without_source_details() {
        for suffix in [
            "[storage]\nbackend = \"memory\"\npath = \"private-marker\"",
            "[storage]\nbackend = \"sqlite\"",
            "[storage]\nbackend = \"postgres\"",
            "[storage]\nbackend = \"sqlite\"\npath = null",
            "[storage]\nbackend = \"memory\"\nbackend = \"sqlite\"",
            "[daemon]\nlisten = \"127.0.0.1:9\"",
            "[unknown]\ntoken = \"private-marker\"",
        ] {
            assert!(
                matches!(
                    read_settings(format!("{MINIMAL}\n{suffix}").as_bytes()),
                    Err(ConfigError::Format)
                ),
                "invalid fixture was not rejected: {suffix}"
            );
        }
        for invalid in [
            b"{\"daemon\":{}}".as_slice(),
            b"\xff",
            b"token = \"private-marker\"",
        ] {
            assert!(matches!(read_settings(invalid), Err(ConfigError::Format)));
        }
        assert!(!format!("{:?}", ConfigError::Format).contains("private-marker"));
    }

    #[test]
    fn bounded_read_accepts_exact_size_only() -> Result<(), ConfigError> {
        let limit = usize::try_from(CONFIG_LIMIT).map_err(|_| ConfigError::Invalid)?;
        let mut source = MINIMAL.as_bytes().to_vec();
        source.resize(limit, b' ');
        read_settings(source.as_slice())?;
        source.push(b' ');
        assert!(matches!(
            read_settings(source.as_slice()),
            Err(ConfigError::Format)
        ));
        Ok(())
    }
}
