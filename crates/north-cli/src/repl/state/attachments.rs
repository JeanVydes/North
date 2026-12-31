//! Multimodal attachment staging, MIME sniffing, size/count bounds, and capability checks.

use super::attachments_mime::{
    detect_mime_from_bytes, detect_mime_with_path, validate_item_against_binding,
};
use crate::repl::precedence::CatalogBinding;
use north_domain::ArtifactId;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Maximum staged attachments allowed per message.
pub const MAX_ATTACHMENTS: usize = 8;
/// Maximum single attachment size (16 MiB, aligned with daemon `DEFAULT_MAX_ARTIFACT_BYTES`).
pub const MAX_ATTACHMENT_BYTES: u64 = 16 * 1024 * 1024;

/// Backing source for a staged attachment (local file path or pasted in-memory bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttachmentSource {
    /// Local file on disk read at upload time.
    File(PathBuf),
    /// In-memory payload captured from clipboard or paste.
    Bytes {
        /// Display name (e.g. `pasted-image.png`).
        name: String,
        /// Raw attachment bytes.
        data: Vec<u8>,
    },
}

/// Lifecycle state of one staged attachment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttachmentStage {
    /// Validated locally and waiting to be uploaded.
    Staged,
    /// Uploading in chunks over RAEP `request.transfer`.
    Uploading {
        /// Bytes acknowledged so far.
        sent_bytes: u64,
        /// Total bytes in the attachment.
        total_bytes: u64,
    },
    /// Uploaded and finalized with a canonical content-addressed blob hex digest.
    Uploaded {
        /// 64-char hex `BlobId` digest.
        blob_id: String,
    },
    /// Persisted in the owning conversation's durable artifact store after commit.
    Persisted {
        /// 64-char hex `BlobId` digest.
        blob_id: String,
    },
    /// Upload aborted or failed.
    Failed {
        /// Failure diagnostic.
        reason: String,
    },
}

/// One multimodal attachment staged for the next send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentItem {
    /// Local source path (empty or synthetic display name for [`AttachmentSource::Bytes`]).
    pub path: PathBuf,
    /// Backing payload source (file or in-memory bytes).
    pub source: AttachmentSource,
    /// Wire media kind (`"image"`, `"document"`, `"audio"`, or `"video"`).
    pub kind: &'static str,
    /// Sniffed MIME type.
    pub mime: &'static str,
    /// Exact byte size.
    pub bytes: u64,
    /// Canonical 64-char SHA-256 hex digest captured at staging time.
    pub digest: String,
    /// Current upload stage.
    pub stage: AttachmentStage,
}

impl AttachmentItem {
    /// Short display label for inline composer chips.
    #[must_use]
    pub fn display_name(&self) -> &str {
        match &self.source {
            AttachmentSource::File(path) => {
                path.file_name().and_then(|n| n.to_str()).unwrap_or("file")
            }
            AttachmentSource::Bytes { name, .. } => name.as_str(),
        }
    }

    /// Concise stage label for inline chip rendering.
    #[must_use]
    pub fn stage_label(&self) -> &'static str {
        match &self.stage {
            AttachmentStage::Staged => "local",
            AttachmentStage::Uploading { .. } => "uploading",
            AttachmentStage::Uploaded { .. } => "uploaded",
            AttachmentStage::Persisted { .. } => "persisted",
            AttachmentStage::Failed { .. } => "failed",
        }
    }
}

/// Errors blocking an invalid attachment before upload.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum AttachmentValidationError {
    /// Attachment count limit reached.
    #[error("attachment limit reached (max {MAX_ATTACHMENTS})")]
    TooMany,
    /// Empty attachment payload.
    #[error("attachment is empty")]
    Empty,
    /// File exceeds global size bound.
    #[error("attachment size {bytes} bytes exceeds limit {MAX_ATTACHMENT_BYTES} bytes")]
    TooLarge {
        /// Actual byte count.
        bytes: u64,
    },
    /// Unsupported magic bytes / extension.
    #[error("unsupported attachment MIME type (image, PDF, audio, video, or UTF-8 document)")]
    UnsupportedMime,
    /// Active model does not declare the required input modality.
    #[error("model '{model}' does not accept '{modality}' input attachments")]
    ModalityUnsupported {
        /// Model display name.
        model: String,
        /// Missing modality.
        modality: &'static str,
    },
    /// Active model supports the modality but rejects this specific MIME type.
    #[error("model '{model}' does not accept '{mime}' for '{modality}' input")]
    MimeNotAcceptedByModel {
        /// Model display name.
        model: String,
        /// Modality identifier.
        modality: &'static str,
        /// Rejected MIME type.
        mime: String,
    },
    /// Attachment exceeds the active model's per-modality byte limit.
    #[error(
        "model '{model}' rejects '{modality}' attachment ({bytes} B exceeds max {max_bytes} B)"
    )]
    TooLargeForModel {
        /// Model display name.
        model: String,
        /// Modality identifier.
        modality: &'static str,
        /// Actual attachment size.
        bytes: u64,
        /// Model's declared byte limit.
        max_bytes: u64,
    },
    /// Prompt contains more items of this modality than the active model permits.
    #[error("model '{model}' allows at most {max_count} '{modality}' attachments (got {count})")]
    TooManyForModality {
        /// Model display name.
        model: String,
        /// Modality identifier.
        modality: &'static str,
        /// Total count in draft.
        count: usize,
        /// Model's declared count limit.
        max_count: u32,
    },
    /// I/O error while opening or reading an attachment file.
    #[error("cannot read attachment '{path}': {detail}")]
    Io {
        /// Source file path.
        path: String,
        /// Human-readable OS error.
        detail: String,
    },
    /// File changed size, MIME type, modality, or content digest after staging.
    #[error("attachment '{name}' changed since staging: {detail}")]
    ModifiedSinceStaged {
        /// Display name of the staged attachment.
        name: String,
        /// Concrete mismatch detail.
        detail: String,
    },
}

/// Validates and stages a file attachment against limits and effective model capabilities.
///
/// # Errors
/// Returns [`AttachmentValidationError`] when count, size, MIME, or capability checks fail.
pub fn stage_attachment(
    path: &Path,
    content: &[u8],
    bytes: u64,
    current_count: usize,
    active_binding: Option<&CatalogBinding>,
) -> Result<AttachmentItem, AttachmentValidationError> {
    if current_count >= MAX_ATTACHMENTS {
        return Err(AttachmentValidationError::TooMany);
    }
    if bytes == 0 {
        return Err(AttachmentValidationError::Empty);
    }
    if bytes > MAX_ATTACHMENT_BYTES {
        return Err(AttachmentValidationError::TooLarge { bytes });
    }
    let (kind, mime) =
        detect_mime_with_path(path, content).ok_or(AttachmentValidationError::UnsupportedMime)?;
    let digest = ArtifactId::of(content).to_string();
    let item = AttachmentItem {
        path: path.to_path_buf(),
        source: AttachmentSource::File(path.to_path_buf()),
        kind,
        mime,
        bytes,
        digest,
        stage: AttachmentStage::Staged,
    };
    if let Some(binding) = active_binding {
        validate_item_against_binding(&item, binding, 1)?;
    }
    Ok(item)
}

/// Validates and stages an in-memory attachment (e.g., pasted clipboard image or document).
///
/// # Errors
/// Returns [`AttachmentValidationError`] when count, size, MIME, or capability checks fail.
pub fn stage_attachment_bytes(
    name: &str,
    data: Vec<u8>,
    current_count: usize,
    active_binding: Option<&CatalogBinding>,
) -> Result<AttachmentItem, AttachmentValidationError> {
    if current_count >= MAX_ATTACHMENTS {
        return Err(AttachmentValidationError::TooMany);
    }
    if data.is_empty() {
        return Err(AttachmentValidationError::Empty);
    }
    let bytes = u64::try_from(data.len()).unwrap_or(u64::MAX);
    if bytes > MAX_ATTACHMENT_BYTES {
        return Err(AttachmentValidationError::TooLarge { bytes });
    }
    let (kind, mime) =
        detect_mime_from_bytes(name, &data).ok_or(AttachmentValidationError::UnsupportedMime)?;
    let digest = ArtifactId::of(&data).to_string();
    let item = AttachmentItem {
        path: PathBuf::from(name),
        source: AttachmentSource::Bytes {
            name: name.to_owned(),
            data,
        },
        kind,
        mime,
        bytes,
        digest,
        stage: AttachmentStage::Staged,
    };
    if let Some(binding) = active_binding {
        validate_item_against_binding(&item, binding, 1)?;
    }
    Ok(item)
}
