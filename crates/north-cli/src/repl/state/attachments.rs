//! Multimodal attachment staging, MIME sniffing, size/count bounds, and capability checks.

use crate::repl::precedence::CatalogBinding;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Maximum staged attachments allowed per message.
pub const MAX_ATTACHMENTS: usize = 8;
/// Maximum single attachment size (16 MiB, aligned with daemon `DEFAULT_MAX_ARTIFACT_BYTES`).
pub const MAX_ATTACHMENT_BYTES: u64 = 16 * 1024 * 1024;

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
    /// Upload aborted or failed.
    Failed {
        /// Failure diagnostic.
        reason: String,
    },
}

/// One multimodal attachment staged for the next send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentItem {
    /// Local source path.
    pub path: PathBuf,
    /// Wire media kind (`"image"` or `"document"`).
    pub kind: &'static str,
    /// Sniffed MIME type (`image/png`, `image/jpeg`, `image/webp`, `image/gif`, `application/pdf`).
    pub mime: &'static str,
    /// Exact byte size.
    pub bytes: u64,
    /// Current upload stage.
    pub stage: AttachmentStage,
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
    /// File exceeds size bound.
    #[error("attachment size {bytes} bytes exceeds limit {MAX_ATTACHMENT_BYTES} bytes")]
    TooLarge {
        /// Actual byte count.
        bytes: u64,
    },
    /// Unsupported magic bytes / extension.
    #[error("unsupported attachment MIME type (supported: PNG, JPEG, WebP, GIF, PDF)")]
    UnsupportedMime,
    /// Active model does not declare the required input modality.
    #[error("model '{model}' does not accept '{modality}' input attachments")]
    ModalityUnsupported {
        /// Model display name.
        model: String,
        /// Missing modality (`image` or `document`).
        modality: &'static str,
    },
}

/// Detects MIME type strictly from file magic bytes (never trusting extension alone).
#[must_use]
pub fn detect_mime(header: &[u8]) -> Option<(&'static str, &'static str)> {
    if header.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some(("image", "image/png"));
    }
    if header.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(("image", "image/jpeg"));
    }
    if header.len() >= 12
        && header.get(0..4) == Some(b"RIFF".as_slice())
        && header.get(8..12) == Some(b"WEBP".as_slice())
    {
        return Some(("image", "image/webp"));
    }
    if header.starts_with(b"GIF87a") || header.starts_with(b"GIF89a") {
        return Some(("image", "image/gif"));
    }
    if header.starts_with(b"%PDF-") {
        return Some(("document", "application/pdf"));
    }
    None
}

/// Validates and stages an attachment against limits and effective model capabilities.
///
/// # Errors
/// Returns [`AttachmentValidationError`] when count, size, MIME, or modality checks fail.
pub fn stage_attachment(
    path: &Path,
    header: &[u8],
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
    let (kind, mime) = detect_mime(header).ok_or(AttachmentValidationError::UnsupportedMime)?;
    if let Some(binding) = active_binding
        && !binding
            .input_modalities
            .iter()
            .any(|m| m.eq_ignore_ascii_case(kind))
    {
        return Err(AttachmentValidationError::ModalityUnsupported {
            model: format!("{}/{}", binding.provider, binding.model),
            modality: kind,
        });
    }
    Ok(AttachmentItem {
        path: path.to_path_buf(),
        kind,
        mime,
        bytes,
        stage: AttachmentStage::Staged,
    })
}
