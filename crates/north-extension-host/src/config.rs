//! North TOML extension declarations at the configuration boundary.

use crate::error::{ConfigError, HostError};
use crate::source::{GitRevision, RepositoryUrl};
use north_extension_api::{ExtensionAlias, PackageName};
use semver::VersionReq;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::str::FromStr;

/// Maximum configured extensions per instance.
pub const MAX_EXTENSIONS: usize = 128;

/// Whether one configured extension participates in composition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Activation {
    /// The extension is part of the active composition.
    Enabled,
    /// The extension is declared but excluded from the active graph.
    Disabled,
}

/// The source of one configured extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtensionSource {
    /// A registry package declaration (recognized, not implemented).
    Registry(RegistrySource),
    /// An exact Git source declaration.
    Git(GitSource),
}

/// A registry package declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegistrySource {
    name: PackageName,
    version: Option<VersionReq>,
}

impl RegistrySource {
    /// The registry package name.
    #[must_use]
    pub fn name(&self) -> &PackageName {
        &self.name
    }

    /// The optional version requirement.
    #[must_use]
    pub fn version(&self) -> Option<&VersionReq> {
        self.version.as_ref()
    }
}

/// An exact Git source declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitSource {
    repository: RepositoryUrl,
    revision: GitRevision,
    package: PackageName,
}

impl GitSource {
    /// The resolved repository identity.
    #[must_use]
    pub fn repository(&self) -> &RepositoryUrl {
        &self.repository
    }

    /// The exact revision.
    #[must_use]
    pub fn revision(&self) -> &GitRevision {
        &self.revision
    }

    /// The selected Cargo package.
    #[must_use]
    pub fn package(&self) -> &PackageName {
        &self.package
    }
}

/// One configured extension under its local alias.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionDeclaration {
    alias: ExtensionAlias,
    activation: Activation,
    source: ExtensionSource,
}

impl ExtensionDeclaration {
    /// The local alias.
    #[must_use]
    pub fn alias(&self) -> &ExtensionAlias {
        &self.alias
    }

    /// Whether the extension is enabled.
    #[must_use]
    pub fn activation(&self) -> Activation {
        self.activation
    }

    /// Whether the extension is enabled.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.activation == Activation::Enabled
    }

    /// The declared source.
    #[must_use]
    pub fn source(&self) -> &ExtensionSource {
        &self.source
    }

    /// The Git source when this declaration uses Git.
    #[must_use]
    pub fn git(&self) -> Option<&GitSource> {
        match &self.source {
            ExtensionSource::Git(git) => Some(git),
            ExtensionSource::Registry(_) => None,
        }
    }
}

/// All extension declarations decoded from one configuration file.
#[derive(Clone, Debug, Default)]
pub struct ExtensionsConfig {
    declarations: Vec<ExtensionDeclaration>,
}

impl ExtensionsConfig {
    /// All declarations in alias order.
    #[must_use]
    pub fn declarations(&self) -> &[ExtensionDeclaration] {
        &self.declarations
    }

    /// Enabled declarations only, in alias order.
    #[must_use]
    pub fn enabled(&self) -> Vec<&ExtensionDeclaration> {
        self.declarations
            .iter()
            .filter(|d| d.is_enabled())
            .collect()
    }

    /// Whether any extension is enabled.
    pub fn any_enabled(&self) -> bool {
        self.declarations
            .iter()
            .any(ExtensionDeclaration::is_enabled)
    }
}

#[derive(Deserialize)]
struct RawConfig {
    #[serde(default)]
    extensions: BTreeMap<String, RawDeclaration>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawDeclaration {
    Text(String),
    Table(RawTable),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTable {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    git: Option<String>,
    #[serde(default)]
    rev: Option<String>,
    #[serde(default)]
    package: Option<String>,
    #[serde(default)]
    disabled: Option<bool>,
}

/// Decodes the `[extensions]` table from bounded configuration bytes.
///
/// # Errors
/// Returns a typed error when the document is malformed or violates a validation rule.
pub fn decode(bytes: &[u8]) -> Result<ExtensionsConfig, HostError> {
    let raw: RawConfig =
        toml::from_slice(bytes).map_err(|_| HostError::Config(ConfigError::Format))?;
    if raw.extensions.len() > MAX_EXTENSIONS {
        return Err(HostError::Config(ConfigError::LimitExceeded));
    }
    let mut declarations = Vec::with_capacity(raw.extensions.len());
    for (alias_text, declaration) in raw.extensions {
        let alias = ExtensionAlias::from_str(&alias_text)
            .map_err(|_| HostError::Config(ConfigError::InvalidAlias))?;
        declarations.push(convert(alias, declaration)?);
    }
    Ok(ExtensionsConfig { declarations })
}

/// Loads and decodes extensions from one configuration file.
///
/// # Errors
/// Returns a typed error when the document cannot be read, exceeds its bound, or fails validation.
pub fn load(config_path: &Path) -> Result<ExtensionsConfig, HostError> {
    let metadata =
        std::fs::metadata(config_path).map_err(|_| HostError::Config(ConfigError::Io))?;
    if metadata.len() > crate::layout::CONFIG_LIMIT {
        return Err(HostError::Config(ConfigError::TooLarge));
    }
    let bytes = crate::layout::read_bounded(config_path, crate::layout::CONFIG_LIMIT)
        .map_err(|_| HostError::Config(ConfigError::Io))?;
    decode(&bytes)
}

fn convert(alias: ExtensionAlias, raw: RawDeclaration) -> Result<ExtensionDeclaration, HostError> {
    match raw {
        RawDeclaration::Text(name) => {
            let package = PackageName::from_str(&name)
                .map_err(|_| HostError::Config(ConfigError::InvalidDeclaration("registry name")))?;
            Ok(ExtensionDeclaration {
                alias,
                activation: Activation::Enabled,
                source: ExtensionSource::Registry(RegistrySource {
                    name: package,
                    version: None,
                }),
            })
        }
        RawDeclaration::Table(table) => convert_table(alias, &table),
    }
}

fn convert_table(
    alias: ExtensionAlias,
    table: &RawTable,
) -> Result<ExtensionDeclaration, HostError> {
    let activation = if table.disabled.unwrap_or(false) {
        Activation::Disabled
    } else {
        Activation::Enabled
    };
    match (table.name.is_some(), table.git.is_some()) {
        (true, false) => {
            if table.rev.is_some() || table.package.is_some() {
                return Err(HostError::Config(ConfigError::InvalidDeclaration(
                    "registry declaration fields",
                )));
            }
            let name = PackageName::from_str(table.name.as_deref().unwrap_or_default())
                .map_err(|_| HostError::Config(ConfigError::InvalidDeclaration("registry name")))?;
            let version = match &table.version {
                Some(text) => Some(
                    VersionReq::parse(text)
                        .map_err(|_| HostError::Config(ConfigError::InvalidSource))?,
                ),
                None => None,
            };
            Ok(ExtensionDeclaration {
                alias,
                activation,
                source: ExtensionSource::Registry(RegistrySource { name, version }),
            })
        }
        (false, true) => {
            if table.version.is_some() {
                return Err(HostError::Config(ConfigError::InvalidDeclaration(
                    "git declaration version field",
                )));
            }
            let repository = RepositoryUrl::new(table.git.as_deref().unwrap_or_default())
                .map_err(|_| HostError::Config(ConfigError::InvalidSource))?;
            let revision = GitRevision::from_str(table.rev.as_deref().unwrap_or_default())
                .map_err(|_| HostError::Config(ConfigError::InvalidSource))?;
            let package_text = table.package.as_deref().unwrap_or_else(|| alias.as_str());
            let package = PackageName::from_str(package_text)
                .map_err(|_| HostError::Config(ConfigError::InvalidDeclaration("package name")))?;
            Ok(ExtensionDeclaration {
                alias,
                activation,
                source: ExtensionSource::Git(GitSource {
                    repository,
                    revision,
                    package,
                }),
            })
        }
        _ => Err(HostError::Config(ConfigError::InvalidDeclaration(
            "exactly one source kind",
        ))),
    }
}
