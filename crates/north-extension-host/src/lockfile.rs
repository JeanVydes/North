//! The typed extensions lockfile.

use crate::config::ExtensionsConfig;
use crate::error::{HostError, LockError};
use crate::source::{GitRevision, RepositoryUrl};
use north_extension_api::extension_api_version;
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;

pub use crate::locked::{
    ArtifactDigest, CargoLockDigest, CompositionDigest, DeclarationDigest, LockedArtifact,
    LockedExtension, LockedRequirement, LockedService, ManifestDigest,
};

/// Supported lockfile format version.
pub const LOCK_FORMAT_VERSION: u32 = 2;
/// Supported launcher artifact format version.
pub const LAUNCHER_FORMAT_VERSION: u32 = 1;

/// The complete typed synchronization record for one instance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionLock {
    format: u32,
    north_source: RepositoryUrl,
    north_revision: GitRevision,
    extension_api: Version,
    launcher_format: u32,
    composition: CompositionDigest,
    declaration_digest: DeclarationDigest,
    #[serde(default)]
    features: Vec<String>,
    #[serde(default)]
    profile: String,
    artifact: Option<LockedArtifact>,
    extensions: Vec<LockedExtension>,
}

impl ExtensionLock {
    /// Constructs a lockfile record.
    #[allow(
        clippy::too_many_arguments,
        reason = "record mirrors the persisted lockfile fields"
    )]
    #[must_use]
    pub fn new(
        north_source: RepositoryUrl,
        north_revision: GitRevision,
        extension_api: Version,
        composition: CompositionDigest,
        declaration_digest: DeclarationDigest,
        features: Vec<String>,
        profile: String,
        artifact: Option<LockedArtifact>,
        extensions: Vec<LockedExtension>,
    ) -> Self {
        Self {
            format: LOCK_FORMAT_VERSION,
            north_source,
            north_revision,
            extension_api,
            launcher_format: LAUNCHER_FORMAT_VERSION,
            composition,
            declaration_digest,
            features,
            profile,
            artifact,
            extensions,
        }
    }

    /// The locked North source identity.
    #[must_use]
    pub fn north_source(&self) -> &RepositoryUrl {
        &self.north_source
    }

    /// The locked North revision.
    #[must_use]
    pub fn north_revision(&self) -> &GitRevision {
        &self.north_revision
    }

    /// The locked composition identity.
    #[must_use]
    pub fn composition(&self) -> &CompositionDigest {
        &self.composition
    }

    /// The locked declaration digest.
    #[must_use]
    pub fn declaration_digest(&self) -> &DeclarationDigest {
        &self.declaration_digest
    }

    /// The locked launcher format version.
    #[must_use]
    pub fn launcher_format(&self) -> u32 {
        self.launcher_format
    }

    /// The locked build profile argument.
    #[must_use]
    pub fn profile(&self) -> &str {
        &self.profile
    }

    /// The locked artifact, when a composition was built.
    #[must_use]
    pub fn artifact(&self) -> Option<&LockedArtifact> {
        self.artifact.as_ref()
    }

    /// Locked extensions in synchronization order.
    #[must_use]
    pub fn extensions(&self) -> &[LockedExtension] {
        &self.extensions
    }
}

/// Loads the lockfile, rejecting unknown formats and oversized documents.
///
/// # Errors
/// Returns a typed error when the document cannot be read, exceeds its bound, or fails validation.
pub fn load(path: &Path) -> Result<ExtensionLock, HostError> {
    let bytes = crate::layout::read_bounded(path, crate::layout::LOCKFILE_LIMIT)
        .map_err(|_| HostError::Lock(LockError::Io))?;
    let lock: ExtensionLock =
        toml::from_slice(&bytes).map_err(|_| HostError::Lock(LockError::Format))?;
    if lock.format != LOCK_FORMAT_VERSION || lock.launcher_format != LAUNCHER_FORMAT_VERSION {
        return Err(HostError::Lock(LockError::UnsupportedVersion));
    }
    validate(&lock)?;
    Ok(lock)
}

fn validate(lock: &ExtensionLock) -> Result<(), HostError> {
    let current = extension_api_version();
    let requirement = format!("^{current}");
    let compatible =
        VersionReq::parse(&requirement).is_ok_and(|req| req.matches(&lock.extension_api));
    if !compatible {
        return Err(HostError::Lock(LockError::IncompatibleApi));
    }
    if !matches!(lock.profile.as_str(), "dev" | "release") {
        return Err(HostError::Lock(LockError::Format));
    }
    let mut features: BTreeSet<&str> = BTreeSet::new();
    for feature in &lock.features {
        if feature != "stock-sqlite" || !features.insert(feature.as_str()) {
            return Err(HostError::Lock(LockError::Format));
        }
    }
    if lock.extensions.len() > crate::config::MAX_EXTENSIONS {
        return Err(HostError::Lock(LockError::Format));
    }
    let mut identities: BTreeSet<&str> = BTreeSet::new();
    let mut aliases: BTreeSet<&str> = BTreeSet::new();
    for extension in &lock.extensions {
        if !identities.insert(extension.identity().as_str())
            || !aliases.insert(extension.alias().as_str())
        {
            return Err(HostError::Lock(LockError::Format));
        }
        for required in extension.requires() {
            if VersionReq::parse(required.version()).is_err() {
                return Err(HostError::Lock(LockError::Format));
            }
        }
    }
    Ok(())
}

/// Loads the lockfile when present; absence is typed, not an I/O failure.
///
/// # Errors
/// Returns an error when the documented preconditions are not met.
pub fn load_optional(path: &Path) -> Result<Option<ExtensionLock>, HostError> {
    if path.exists() {
        Ok(Some(load(path)?))
    } else {
        Ok(None)
    }
}

/// Serializes and atomically publishes the lockfile.
///
/// # Errors
/// Returns an error when the documented preconditions are not met.
pub fn store(path: &Path, lock: &ExtensionLock) -> Result<(), HostError> {
    let text = toml::to_string(lock).map_err(|_| HostError::Lock(LockError::Format))?;
    let text_len = u64::try_from(text.len()).unwrap_or(u64::MAX);
    if text_len > crate::layout::LOCKFILE_LIMIT {
        return Err(HostError::Lock(LockError::TooLarge));
    }
    crate::layout::write_atomic(path, text.as_bytes()).map_err(|_| HostError::Lock(LockError::Io))
}

/// Canonical digest of enabled Git declarations, independent of aliases.
#[must_use]
pub fn declaration_digest(config: &ExtensionsConfig) -> DeclarationDigest {
    let mut lines: Vec<String> = Vec::new();
    for declaration in config.enabled() {
        if let Some(git) = declaration.git() {
            lines.push(format!(
                "{}\n{}\n{}\n",
                git.repository(),
                git.revision(),
                git.package()
            ));
        }
    }
    lines.sort();
    DeclarationDigest::from_digest_hex(crate::layout::sha256_hex(lines.concat().as_bytes()))
}
