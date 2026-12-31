//! Bounded full-file attachment staging and TOCTOU-free pre-upload verification.

use super::attachments::{
    AttachmentItem, AttachmentSource, AttachmentStage, AttachmentValidationError,
    MAX_ATTACHMENT_BYTES, MAX_ATTACHMENTS, stage_attachment,
};
use super::attachments_mime::{detect_mime_with_path, validate_item_against_binding};
use crate::repl::precedence::CatalogBinding;
use north_domain::ArtifactId;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

/// Exact attachment payload verified immediately before wire transfer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedAttachmentPayload {
    /// Exact bytes that were validated and MUST be transferred without re-reading.
    pub bytes: Vec<u8>,
    /// Verified wire media kind (`image`, `document`, `audio`, or `video`).
    pub kind: &'static str,
    /// Verified MIME type.
    pub mime: &'static str,
    /// Verified byte length (`bytes.len()`).
    pub size: u64,
    /// Verified 64-char SHA-256 hex digest.
    pub digest: String,
}

fn read_bounded_file(path: &Path) -> Result<Vec<u8>, AttachmentValidationError> {
    let io_err = |err: std::io::Error| AttachmentValidationError::Io {
        path: path.display().to_string(),
        detail: err.to_string(),
    };
    let file = std::fs::File::open(path).map_err(io_err)?;
    let meta = file.metadata().map_err(io_err)?;
    if !meta.is_file() {
        return Err(AttachmentValidationError::Io {
            path: path.display().to_string(),
            detail: "not a regular file".to_owned(),
        });
    }
    if meta.len() > MAX_ATTACHMENT_BYTES {
        return Err(AttachmentValidationError::TooLarge { bytes: meta.len() });
    }
    let limit = MAX_ATTACHMENT_BYTES.saturating_add(1);
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes).map_err(io_err)?;
    let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if len == 0 {
        return Err(AttachmentValidationError::Empty);
    }
    if len > MAX_ATTACHMENT_BYTES {
        return Err(AttachmentValidationError::TooLarge { bytes: len });
    }
    Ok(bytes)
}

/// Opens, reads (bounded), sniffs full-file MIME, hashes, and validates a file attachment.
///
/// Uses a single open file handle so metadata checks and MIME/digest inspection
/// never operate on different directory entries.
///
/// # Errors
/// Returns [`AttachmentValidationError`] on I/O, size, MIME, or model-limit failure.
pub fn stage_attachment_file(
    path: &Path,
    current_count: usize,
    active_binding: Option<&CatalogBinding>,
) -> Result<AttachmentItem, AttachmentValidationError> {
    if current_count >= MAX_ATTACHMENTS {
        return Err(AttachmentValidationError::TooMany);
    }
    let bytes = read_bounded_file(path)?;
    let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    stage_attachment(path, &bytes, len, current_count, active_binding)
}

/// Reads and verifies one staged attachment against its recorded size, MIME, modality,
/// and SHA-256 digest, returning the exact byte buffer to upload.
///
/// Returns `Ok(None)` when the attachment is already `Uploaded` or `Persisted`
/// (verifying its stored blob ID still matches its staged digest).
///
/// # Errors
/// Returns [`AttachmentValidationError`] if the file changed, cannot be read, or fails bounds.
pub fn verify_attachment_payload(
    item: &AttachmentItem,
) -> Result<Option<VerifiedAttachmentPayload>, AttachmentValidationError> {
    let name = item.display_name().to_owned();
    match &item.stage {
        AttachmentStage::Uploaded { blob_id } | AttachmentStage::Persisted { blob_id } => {
            if !item.digest.is_empty() && item.digest != *blob_id {
                return Err(AttachmentValidationError::ModifiedSinceStaged {
                    name,
                    detail: "uploaded blob digest does not match staged digest".to_owned(),
                });
            }
            return Ok(None);
        }
        AttachmentStage::Staged
        | AttachmentStage::Uploading { .. }
        | AttachmentStage::Failed { .. } => {}
    }

    let bytes = match &item.source {
        AttachmentSource::File(path) => read_bounded_file(path)?,
        AttachmentSource::Bytes { data, .. } => {
            let len = u64::try_from(data.len()).unwrap_or(u64::MAX);
            if len == 0 {
                return Err(AttachmentValidationError::Empty);
            }
            if len > MAX_ATTACHMENT_BYTES {
                return Err(AttachmentValidationError::TooLarge { bytes: len });
            }
            data.clone()
        }
    };
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if size != item.bytes {
        return Err(AttachmentValidationError::ModifiedSinceStaged {
            name,
            detail: format!("size changed from {} to {size} bytes", item.bytes),
        });
    }
    let (kind, mime) = detect_mime_with_path(&item.path, &bytes).ok_or_else(|| {
        AttachmentValidationError::ModifiedSinceStaged {
            name: name.clone(),
            detail: "MIME type is no longer supported".to_owned(),
        }
    })?;
    if kind != item.kind || mime != item.mime {
        return Err(AttachmentValidationError::ModifiedSinceStaged {
            name,
            detail: format!(
                "MIME/modality changed from {}/{} to {kind}/{mime}",
                item.kind, item.mime
            ),
        });
    }
    let digest = ArtifactId::of(&bytes).to_string();
    if digest != item.digest {
        return Err(AttachmentValidationError::ModifiedSinceStaged {
            name,
            detail: "file content digest changed since staging".to_owned(),
        });
    }
    Ok(Some(VerifiedAttachmentPayload {
        bytes,
        kind,
        mime,
        size,
        digest,
    }))
}

/// Verifies every attachment in `items` against disk/memory AND re-validates
/// aggregate per-modality limits against `binding` using freshly measured metadata.
///
/// The returned buffers MUST be transferred verbatim without re-reading disk.
///
/// # Errors
/// Returns the first [`AttachmentValidationError`] encountered before any upload starts.
pub fn prepare_attachments_for_upload(
    items: &[AttachmentItem],
    binding: &CatalogBinding,
) -> Result<Vec<Option<VerifiedAttachmentPayload>>, AttachmentValidationError> {
    if items.len() > MAX_ATTACHMENTS {
        return Err(AttachmentValidationError::TooMany);
    }
    let mut payloads = Vec::with_capacity(items.len());
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    for item in items {
        let verified = verify_attachment_payload(item)?;
        let (kind, mime, bytes, digest) = match &verified {
            Some(p) => (p.kind, p.mime, p.size, p.digest.clone()),
            None => (item.kind, item.mime, item.bytes, item.digest.clone()),
        };
        let count = counts.entry(kind).or_insert(0);
        *count = count.saturating_add(1);
        let fresh = AttachmentItem {
            path: item.path.clone(),
            source: item.source.clone(),
            kind,
            mime,
            bytes,
            digest,
            stage: item.stage.clone(),
        };
        validate_item_against_binding(&fresh, binding, *count)?;
        payloads.push(verified);
    }
    Ok(payloads)
}
