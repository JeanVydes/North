//! Backend-agnostic, conversation-scoped artifact storage contracts.
//!
//! Artifacts belong strictly to one [`ConversationId`], are addressed by
//! verified content digest ([`BlobId`]), and carry typed metadata. This module
//! defines no filesystem paths, directories, or persistence encodings.

use crate::error::{InvalidInput, StoreError};
use crate::identity::ConversationId;
use jiff::Timestamp;
use norte_core::{BlobId, MediaKind, MimeType};
use serde::{Deserialize, Deserializer, Serialize};

/// Maximum length of an optional artifact display name in UTF-8 bytes.
pub const MAX_ARTIFACT_NAME_BYTES: usize = 256;

/// Validated, path-safe optional display name for a conversation artifact.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct ArtifactName(String);

impl ArtifactName {
    /// Validates a display name, rejecting empty values, excessive length,
    /// path separators, traversal sequences, NULs, and control characters.
    ///
    /// # Errors
    /// Returns [`StoreError::InvalidInput`] with [`InvalidInput::InvalidArtifactName`].
    pub fn new(value: impl Into<String>) -> Result<Self, StoreError> {
        let name = value.into();
        let bad = name.is_empty()
            || name.len() > MAX_ARTIFACT_NAME_BYTES
            || name.contains('/')
            || name.contains('\\')
            || name.contains('\0')
            || name == "."
            || name == ".."
            || name.contains("..")
            || name.chars().any(char::is_control)
            || name.trim().is_empty();
        if bad {
            return Err(StoreError::InvalidInput(InvalidInput::InvalidArtifactName));
        }
        Ok(Self(name))
    }

    /// Borrowed display name string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for ArtifactName {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::new(raw).map_err(serde::de::Error::custom)
    }
}

mod conversation_id_serde {
    use super::ConversationId;
    use serde::{Deserialize, Deserializer, Serializer};
    use std::str::FromStr;

    pub(super) fn serialize<S: Serializer>(
        id: &ConversationId,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&id.to_string())
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<ConversationId, D::Error> {
        let raw = String::deserialize(deserializer)?;
        ConversationId::from_str(&raw).map_err(serde::de::Error::custom)
    }
}

/// Verifiable metadata of one artifact persisted under one conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConversationArtifactMeta {
    /// Content-addressed digest verifying stored artifact bytes.
    pub id: BlobId,
    /// Owning conversation identity (cross-conversation access is forbidden).
    #[serde(with = "conversation_id_serde")]
    pub conversation: ConversationId,
    /// Media modality classification.
    pub kind: MediaKind,
    /// Verified MIME type.
    pub mime: MimeType,
    /// Exact payload byte length.
    pub bytes: u64,
    /// Optional validated display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<ArtifactName>,
    /// UTC timestamp recorded when first persisted.
    pub stored_at: Timestamp,
}

/// Request to persist one immutable artifact under a conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PutArtifact {
    /// Owning conversation identity.
    pub conversation: ConversationId,
    /// Media modality classification.
    pub kind: MediaKind,
    /// MIME type of `bytes`.
    pub mime: MimeType,
    /// Optional validated display name.
    pub name: Option<ArtifactName>,
    /// Raw immutable payload bytes.
    pub bytes: Vec<u8>,
}

/// Full retrieved artifact carrying both verified metadata and raw bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactRecord {
    /// Verified artifact metadata.
    pub meta: ConversationArtifactMeta,
    /// Raw bytes verified to match `meta.id` and `meta.bytes`.
    pub bytes: Vec<u8>,
}

/// Backend-agnostic resource limits enforced per conversation for artifacts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArtifactLimits {
    /// Maximum byte size of a single stored artifact (default 16 MiB).
    pub max_artifact_bytes: usize,
    /// Maximum distinct artifacts retained in one conversation (default 128).
    pub max_artifacts_per_conversation: usize,
    /// Maximum total bytes across all artifacts in one conversation (default 128 MiB).
    pub max_conversation_artifact_bytes: usize,
}

impl Default for ArtifactLimits {
    fn default() -> Self {
        Self {
            max_artifact_bytes: 16 * 1024 * 1024,
            max_artifacts_per_conversation: 128,
            max_conversation_artifact_bytes: 128 * 1024 * 1024,
        }
    }
}
