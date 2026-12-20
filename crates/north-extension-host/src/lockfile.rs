//! The typed extensions lockfile.

use crate::config::ExtensionsConfig;
use crate::error::{HostError, LockError};
pub use crate::locked::{LockedArtifact, LockedExtension, LockedRequirement, LockedService};
use crate::source::GitRevision;
use semver::Version;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Supported lockfile format version.
pub const LOCK_FORMAT_VERSION: u32 = 1;
/// Supported launcher artifact format version.
pub const LAUNCHER_FORMAT_VERSION: u32 = 1;

/// The complete typed synchronization record for one instance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionLock {
    format: u32,
    north_source: String,
    north_revision: GitRevision,
    extension_api: Version,
    launcher_format: u32,
    composition: String,
    declaration_digest: String,
    #[serde(default)]
    features: Vec<String>,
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
        north_source: String,
        north_revision: GitRevision,
        extension_api: Version,
        composition: String,
        declaration_digest: String,
        features: Vec<String>,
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
            artifact,
            extensions,
        }
    }

    /// The locked North source text.
    #[must_use]
    pub fn north_source(&self) -> &str {
        &self.north_source
    }

    /// The locked North revision.
    #[must_use]
    pub fn north_revision(&self) -> &GitRevision {
        &self.north_revision
    }

    /// The locked composition identity.
    #[must_use]
    pub fn composition(&self) -> &str {
        &self.composition
    }

    /// The locked declaration digest.
    #[must_use]
    pub fn declaration_digest(&self) -> &str {
        &self.declaration_digest
    }

    /// The locked launcher format version.
    #[must_use]
    pub fn launcher_format(&self) -> u32 {
        self.launcher_format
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
    Ok(lock)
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
pub fn declaration_digest(config: &ExtensionsConfig) -> String {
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
    crate::layout::sha256_hex(lines.concat().as_bytes())
}
