//! Typed service-contract declarations and manifest domain types.

use crate::identity::{
    ExtensionDescription, ExtensionId, ExtensionLicense, ExtensionName, ServiceId,
};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Version of the extension API implemented by this crate.
pub const EXTENSION_API_VERSION: (u64, u64, u64) = (0, 1, 0);

/// The extension API version implemented by this crate.
#[must_use]
pub fn extension_api_version() -> Version {
    Version::new(
        EXTENSION_API_VERSION.0,
        EXTENSION_API_VERSION.1,
        EXTENSION_API_VERSION.2,
    )
}

/// How many compatible providers a requirement admits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Cardinality {
    /// Precisely one compatible enabled provider.
    ExactlyOne,
    /// Zero or one compatible enabled provider.
    ZeroOrOne,
    /// At least one compatible enabled provider.
    OneOrMore,
    /// Any number of compatible enabled providers.
    ZeroOrMore,
}

impl Cardinality {
    /// Whether this cardinality admits more than one provider.
    #[must_use]
    pub fn permits_multiple(self) -> bool {
        matches!(self, Self::OneOrMore | Self::ZeroOrMore)
    }
}

/// One service contracted by an extension.
pub trait ServiceContract: 'static {
    /// The Rust service type published for this contract.
    type Service: ?Sized + Send + Sync + 'static;

    /// Canonical declarative service identity.
    const ID: &'static str;
    /// Semantic version of the contract.
    const VERSION: &'static str;
}

/// A service offered by an extension at one exact version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvidedService {
    version: Version,
}

impl ProvidedService {
    /// Constructs a provided-service declaration.
    #[must_use]
    pub fn new(version: Version) -> Self {
        Self { version }
    }

    /// The exact provided version.
    #[must_use]
    pub fn version(&self) -> &Version {
        &self.version
    }
}

/// A service required by an extension under a version requirement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequiredService {
    version: VersionReq,
    cardinality: Cardinality,
}

impl RequiredService {
    /// Constructs a required-service declaration.
    #[must_use]
    pub fn new(version: VersionReq, cardinality: Cardinality) -> Self {
        Self {
            version,
            cardinality,
        }
    }

    /// The version requirement a provider version must satisfy.
    #[must_use]
    pub fn version_requirement(&self) -> &VersionReq {
        &self.version
    }

    /// The required provider cardinality.
    #[must_use]
    pub fn cardinality(&self) -> Cardinality {
        self.cardinality
    }
}

/// Canonical extension identity and descriptive metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionIdentity {
    id: ExtensionId,
    name: ExtensionName,
    version: Version,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<ExtensionDescription>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    license: Option<ExtensionLicense>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repository: Option<String>,
}

impl ExtensionIdentity {
    /// Constructs an extension identity.
    #[must_use]
    pub fn new(
        id: ExtensionId,
        name: ExtensionName,
        version: Version,
        description: Option<ExtensionDescription>,
        license: Option<ExtensionLicense>,
        repository: Option<String>,
    ) -> Self {
        Self {
            id,
            name,
            version,
            description,
            license,
            repository,
        }
    }

    /// The canonical extension identity.
    #[must_use]
    pub fn id(&self) -> &ExtensionId {
        &self.id
    }

    /// The display name.
    #[must_use]
    pub fn name(&self) -> &ExtensionName {
        &self.name
    }

    /// The exact extension version.
    #[must_use]
    pub fn version(&self) -> &Version {
        &self.version
    }

    /// The optional description.
    #[must_use]
    pub fn description(&self) -> Option<&ExtensionDescription> {
        self.description.as_ref()
    }

    /// The optional license text.
    #[must_use]
    pub fn license(&self) -> Option<&ExtensionLicense> {
        self.license.as_ref()
    }

    /// The optional descriptive repository text.
    #[must_use]
    pub fn repository(&self) -> Option<&str> {
        self.repository.as_deref()
    }
}

/// The host extension API version an extension was built against.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiCompatibility {
    extension_api: Version,
}

impl ApiCompatibility {
    /// Constructs a compatibility declaration.
    #[must_use]
    pub fn new(extension_api: Version) -> Self {
        Self { extension_api }
    }

    /// The declared extension API version.
    #[must_use]
    pub fn extension_api(&self) -> &Version {
        &self.extension_api
    }
}

/// The complete declarative manifest of one extension package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionManifest {
    identity: ExtensionIdentity,
    compatibility: ApiCompatibility,
    #[serde(default)]
    provides: BTreeMap<ServiceId, ProvidedService>,
    #[serde(default)]
    requires: BTreeMap<ServiceId, RequiredService>,
}

impl ExtensionManifest {
    /// Constructs a manifest from validated parts.
    #[must_use]
    pub fn new(
        identity: ExtensionIdentity,
        compatibility: ApiCompatibility,
        provides: BTreeMap<ServiceId, ProvidedService>,
        requires: BTreeMap<ServiceId, RequiredService>,
    ) -> Self {
        Self {
            identity,
            compatibility,
            provides,
            requires,
        }
    }

    /// The extension identity.
    #[must_use]
    pub fn identity(&self) -> &ExtensionIdentity {
        &self.identity
    }

    /// The canonical extension identity.
    #[must_use]
    pub fn id(&self) -> &ExtensionId {
        self.identity.id()
    }

    /// The API compatibility declaration.
    #[must_use]
    pub fn compatibility(&self) -> &ApiCompatibility {
        &self.compatibility
    }

    /// Services this extension provides, by service identity.
    #[must_use]
    pub fn provides(&self) -> &BTreeMap<ServiceId, ProvidedService> {
        &self.provides
    }

    /// Services this extension requires, by service identity.
    #[must_use]
    pub fn requires(&self) -> &BTreeMap<ServiceId, RequiredService> {
        &self.requires
    }
}
