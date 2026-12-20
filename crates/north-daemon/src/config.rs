//! Typed daemon configuration and checks for the local trust boundary.

use north_runtime::Owner;
use std::{net::SocketAddr, num::NonZeroUsize};
use thiserror::Error;

use {
    crate::provider::ProviderConfig,
    north_runtime::{PrincipalId, ScopeId},
    north_selection::BindingAlias,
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
    #[serde(default)]
    extension_grants: std::collections::BTreeMap<String, GrantSettings>,
    #[serde(default)]
    inference: InferenceSettings,
    #[serde(default)]
    #[allow(
        clippy::zero_sized_map_values,
        reason = "the extensions table is decoded by the extension host boundary; here it is only tolerated"
    )]
    extensions: Option<std::collections::BTreeMap<String, serde::de::IgnoredAny>>,
}

/// Inference composition settings, independent of the RAEP text endpoint.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct InferenceSettings {
    #[serde(default)]
    default_binding: Option<BindingAlias>,
}

/// Explicit per-extension authority over installed bindings.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantSettings {
    #[serde(default)]
    bindings: Vec<BindingAlias>,
}

fn validate_grants(
    provider: Option<&ProviderConfig>,
    grants: std::collections::BTreeMap<String, GrantSettings>,
) -> Result<
    std::collections::BTreeMap<
        north_extension_api::ExtensionId,
        std::collections::BTreeSet<BindingAlias>,
    >,
    ConfigError,
> {
    let mut validated = std::collections::BTreeMap::new();
    for (name, grant) in grants {
        let extension =
            north_extension_api::ExtensionId::new(name).map_err(|_| ConfigError::Invalid)?;
        let aliases: std::collections::BTreeSet<BindingAlias> =
            grant.bindings.into_iter().collect();
        for alias in &aliases {
            match provider {
                Some(provider) if provider.installs(alias) => {}
                _ => return Err(ConfigError::Invalid),
            }
        }
        validated.insert(extension, aliases);
    }
    Ok(validated)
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
    pub(crate) binding: BindingAlias,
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
    pub(crate) extension_grants: std::collections::BTreeMap<
        north_extension_api::ExtensionId,
        std::collections::BTreeSet<BindingAlias>,
    >,
    pub(crate) inference_default: Option<BindingAlias>,
}

impl Instance {
    pub(crate) fn load(path: &Path) -> Result<Self, ConfigError> {
        let Settings {
            daemon,
            supervisor,
            raep,
            provider,
            storage,
            extension_grants,
            inference,
            extensions: _extensions,
        } = read_settings(File::open(path).map_err(|_| ConfigError::Io)?)?;
        let extension_grants = validate_grants(provider.as_ref(), extension_grants)?;
        // The inference default is its own composition choice; it does not
        // depend on whether the stock RAEP text operation is exposed.
        if let Some(alias) = &inference.default_binding
            && !provider
                .as_ref()
                .is_some_and(|provider| provider.installs(alias))
        {
            return Err(ConfigError::Invalid);
        }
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
        if let Some(text) = &daemon.text {
            if !text.descriptor.resources.is_empty() {
                return Err(ConfigError::Invalid);
            }
            // The configured default is an installed alias; the host never
            // silently falls back to another binding.
            if let Some(provider) = &provider
                && !provider.installs(&text.binding)
            {
                return Err(ConfigError::Invalid);
            }
        }
        Ok(Self {
            runtime,
            protocol,
            #[cfg(feature = "stock-sqlite")]
            database,
            provider,
            text: daemon.text,
            extension_grants,
            inference_default: inference.default_binding,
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
#[path = "../tests/private/config.rs"]
mod tests;
