//! Locked extension and artifact records.

use north_extension_api::{Cardinality, ExtensionAlias, ExtensionId, ServiceId};
use semver::Version;
use serde::{Deserialize, Deserializer, Serialize, de};
use std::fmt;

use crate::source::ResolvedGitOrigin;

fn valid_digest_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

macro_rules! digest_type {
    ($name:ident, $message:literal) => {
        #[doc = concat!("Validated ", stringify!($name), " identity.")]
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            /// Validates a lowercase hex digest at a serialization boundary.
            ///
            /// # Errors
            /// Returns a lockfile format error when the digest is malformed.
            pub fn parse_hex(value: impl Into<String>) -> Result<Self, crate::error::LockError> {
                let value = value.into();
                if valid_digest_hex(&value) {
                    Ok(Self(value))
                } else {
                    Err(crate::error::LockError::InvalidDigest)
                }
            }

            /// Wraps output of the internal SHA-256 hex helper.
            pub(crate) fn from_digest_hex(value: String) -> Self {
                Self(value)
            }

            /// Borrows the validated digest text.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = String::deserialize(deserializer)?;
                Self::parse_hex(value).map_err(de::Error::custom)
            }
        }
    };
}

digest_type!(ArtifactDigest, "invalid artifact digest");
digest_type!(CargoLockDigest, "invalid cargo lock digest");
digest_type!(ManifestDigest, "invalid manifest digest");
digest_type!(CompositionDigest, "invalid composition digest");
digest_type!(DeclarationDigest, "invalid declaration digest");

/// The published composed-host artifact record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedArtifact {
    digest: ArtifactDigest,
    cargo_lock_digest: CargoLockDigest,
    target: String,
    compiler: String,
}

impl LockedArtifact {
    /// Constructs an artifact record.
    #[must_use]
    pub fn new(
        digest: ArtifactDigest,
        cargo_lock_digest: CargoLockDigest,
        target: String,
        compiler: String,
    ) -> Self {
        Self {
            digest,
            cargo_lock_digest,
            target,
            compiler,
        }
    }

    /// The artifact SHA-256 digest.
    #[must_use]
    pub fn digest(&self) -> &ArtifactDigest {
        &self.digest
    }

    /// The generated Cargo.lock digest.
    #[must_use]
    pub fn cargo_lock_digest(&self) -> &CargoLockDigest {
        &self.cargo_lock_digest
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
    manifest_digest: ManifestDigest,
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
        manifest_digest: ManifestDigest,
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
    pub fn manifest_digest(&self) -> &ManifestDigest {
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
