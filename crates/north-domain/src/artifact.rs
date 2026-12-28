//! Canonical identity mapping between RAEP `ResourceId` and native `norte_core::BlobId`.
//!
//! Single source of truth used by both `north-daemon` (`ContentTransfer` + `BlobStore`)
//! and `north-client` (chunked artifact uploads).

use norte_core::BlobId;
use raep_types::{ExtensionName, ExtensionResourceRef, ResourceId, ResourceRef};
use std::{fmt, str::FromStr};

/// Canonical RAEP extension resource kind owning North artifact transfers and blobs.
pub const ARTIFACT_EXTENSION_NAME: &str = "north.artifact";

/// Prefix distinguishing in-flight upload staging resources from finalized content blobs.
pub const TRANSFER_RESOURCE_PREFIX: &str = "xfer:";

/// Prefix identifying finalized content-addressed artifact blobs.
pub const BLOB_RESOURCE_PREFIX: &str = "blob:";

/// Validation error while converting a [`ResourceId`] into an [`ArtifactId`] or transfer handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid north artifact resource identifier")]
pub struct ArtifactIdError;

/// Content-addressed artifact identifier wrapping the native [`BlobId`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ArtifactId(BlobId);

impl ArtifactId {
    /// Wraps a native content-addressed [`BlobId`].
    #[must_use]
    pub const fn new(blob: BlobId) -> Self {
        Self(blob)
    }

    /// Computes the content-addressed artifact identifier for `bytes`.
    #[must_use]
    pub fn of(bytes: &[u8]) -> Self {
        Self(BlobId::of(bytes))
    }

    /// Returns the underlying native [`BlobId`].
    #[must_use]
    pub const fn blob_id(self) -> BlobId {
        self.0
    }

    /// Encodes this finalized artifact as a canonical RAEP [`ResourceId`].
    ///
    /// # Errors
    /// Returns [`ArtifactIdError`] only if RAEP rejects the formatted id.
    pub fn to_resource_id(self) -> Result<ResourceId, ArtifactIdError> {
        ResourceId::new(format!("{BLOB_RESOURCE_PREFIX}{}", self.0.to_hex()))
            .map_err(|_| ArtifactIdError)
    }

    /// Encodes this finalized artifact as a RAEP [`ResourceRef`].
    ///
    /// # Errors
    /// Returns [`ArtifactIdError`] only if RAEP rejects the extension name or id.
    pub fn to_resource_ref<R>(self) -> Result<ResourceRef<R>, ArtifactIdError> {
        let kind = ExtensionName::new(ARTIFACT_EXTENSION_NAME).map_err(|_| ArtifactIdError)?;
        Ok(ResourceRef::Extension(ExtensionResourceRef {
            kind,
            id: self.to_resource_id()?,
        }))
    }

    /// Parses a finalized artifact [`ResourceId`] strictly back into its [`BlobId`].
    ///
    /// # Errors
    /// Returns [`ArtifactIdError`] if the prefix or 64-char hex digest is invalid.
    pub fn from_resource_id(id: &ResourceId) -> Result<Self, ArtifactIdError> {
        let hex = id
            .as_str()
            .strip_prefix(BLOB_RESOURCE_PREFIX)
            .ok_or(ArtifactIdError)?;
        let blob = BlobId::from_str(hex).map_err(|_| ArtifactIdError)?;
        Ok(Self(blob))
    }
}

impl fmt::Display for ArtifactId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0.to_hex())
    }
}

/// Returns whether `id` uses the in-flight staging prefix (`xfer:`).
#[must_use]
pub fn is_transfer_resource_id(id: &ResourceId) -> bool {
    id.as_str()
        .strip_prefix(TRANSFER_RESOURCE_PREFIX)
        .is_some_and(|rest| !rest.is_empty())
}

/// Builds a canonical `north.artifact` extension resource reference for an arbitrary id.
///
/// # Errors
/// Returns [`ArtifactIdError`] if the extension name cannot be constructed.
pub fn artifact_resource_ref<R>(id: ResourceId) -> Result<ResourceRef<R>, ArtifactIdError> {
    let kind = ExtensionName::new(ARTIFACT_EXTENSION_NAME).map_err(|_| ArtifactIdError)?;
    Ok(ResourceRef::Extension(ExtensionResourceRef { kind, id }))
}
