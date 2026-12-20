//! Locked extension and artifact records.

use north_extension_api::{Cardinality, ExtensionAlias, ExtensionId, ServiceId};
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::source::ResolvedGitOrigin;

/// The published composed-host artifact record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedArtifact {
    digest: String,
    cargo_lock_digest: String,
    path: String,
    target: String,
    compiler: String,
}

impl LockedArtifact {
    /// Constructs an artifact record.
    #[must_use]
    pub fn new(
        digest: String,
        cargo_lock_digest: String,
        path: String,
        target: String,
        compiler: String,
    ) -> Self {
        Self {
            digest,
            cargo_lock_digest,
            path,
            target,
            compiler,
        }
    }

    /// The artifact SHA-256 digest.
    #[must_use]
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// The artifact path relative to the instance root.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }
}

/// One locked extension declaration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedExtension {
    alias: ExtensionAlias,
    identity: ExtensionId,
    version: Version,
    origin: ResolvedGitOrigin,
    manifest_digest: String,
    #[serde(default)]
    provides: Vec<LockedService>,
    #[serde(default)]
    requires: Vec<LockedRequirement>,
}

impl LockedExtension {
    /// Constructs a locked extension record.
    #[must_use]
    pub fn new(
        alias: ExtensionAlias,
        identity: ExtensionId,
        version: Version,
        origin: ResolvedGitOrigin,
        manifest_digest: String,
        provides: Vec<LockedService>,
        requires: Vec<LockedRequirement>,
    ) -> Self {
        Self {
            alias,
            identity,
            version,
            origin,
            manifest_digest,
            provides,
            requires,
        }
    }

    /// The local alias at synchronization time.
    #[must_use]
    pub fn alias(&self) -> &ExtensionAlias {
        &self.alias
    }

    /// The canonical extension identity.
    #[must_use]
    pub fn identity(&self) -> &ExtensionId {
        &self.identity
    }

    /// The resolved origin.
    #[must_use]
    pub fn origin(&self) -> &ResolvedGitOrigin {
        &self.origin
    }

    /// The manifest digest.
    #[must_use]
    pub fn manifest_digest(&self) -> &str {
        &self.manifest_digest
    }

    /// Declared provided services.
    #[must_use]
    pub fn provides(&self) -> &[LockedService] {
        &self.provides
    }

    /// Declared required services.
    #[must_use]
    pub fn requires(&self) -> &[LockedRequirement] {
        &self.requires
    }
}

/// One locked provided service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedService {
    id: ServiceId,
    version: Version,
}

impl LockedService {
    /// Constructs a locked provided service.
    #[must_use]
    pub fn new(id: ServiceId, version: Version) -> Self {
        Self { id, version }
    }

    /// The service identity.
    #[must_use]
    pub fn id(&self) -> &ServiceId {
        &self.id
    }

    /// The exact provided version.
    #[must_use]
    pub fn version(&self) -> &Version {
        &self.version
    }
}

/// One locked required service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedRequirement {
    id: ServiceId,
    version: String,
    cardinality: Cardinality,
}

impl LockedRequirement {
    /// Constructs a locked required service.
    #[must_use]
    pub fn new(id: ServiceId, version: String, cardinality: Cardinality) -> Self {
        Self {
            id,
            version,
            cardinality,
        }
    }

    /// The service identity.
    #[must_use]
    pub fn id(&self) -> &ServiceId {
        &self.id
    }

    /// The declared version requirement text.
    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    /// The declared cardinality.
    #[must_use]
    pub fn cardinality(&self) -> Cardinality {
        self.cardinality
    }
}

/// The selected package of one locked extension, for composition checks.
#[must_use]
pub fn locked_package(extension: &LockedExtension) -> &north_extension_api::PackageName {
    extension.origin.package()
}
