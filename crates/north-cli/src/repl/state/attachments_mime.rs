//! Magic-byte, UTF-8 document MIME sniffing, and model capability validation.

use super::attachments::{AttachmentItem, AttachmentValidationError, MAX_ATTACHMENTS};
use crate::repl::precedence::CatalogBinding;
use std::collections::BTreeMap;
use std::path::Path;

/// Detects binary media MIME types strictly from magic bytes (never trusting extension alone).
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
    if header.len() >= 12
        && header.get(0..4) == Some(b"RIFF".as_slice())
        && header.get(8..12) == Some(b"WAVE".as_slice())
    {
        return Some(("audio", "audio/wav"));
    }
    if header.starts_with(b"ID3")
        || (header.len() >= 2
            && header.first() == Some(&0xFF)
            && header.get(1).is_some_and(|b| b & 0xE0 == 0xE0))
    {
        return Some(("audio", "audio/mpeg"));
    }
    if header.starts_with(b"OggS") {
        return Some(("audio", "audio/ogg"));
    }
    if header.starts_with(b"fLaC") {
        return Some(("audio", "audio/flac"));
    }
    if header.len() >= 12 && header.get(4..8) == Some(b"ftyp".as_slice()) {
        return Some(("video", "video/mp4"));
    }
    if header.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some(("video", "video/webm"));
    }
    None
}

/// Detects MIME from magic bytes first, then validated UTF-8 text documents by extension.
///
/// Rejects NUL bytes and invalid UTF-8 on text document extensions so binary data is
/// never silently disguised as text.
#[must_use]
pub fn detect_mime_with_path(path: &Path, sample: &[u8]) -> Option<(&'static str, &'static str)> {
    if let Some(found) = detect_mime(sample) {
        return Some(found);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())?
        .to_ascii_lowercase();
    let mime = match ext.as_str() {
        "txt" | "log" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "json" => "application/json",
        "csv" => "text/csv",
        "xml" => "application/xml",
        "html" | "htm" => "text/html",
        "toml" => "application/toml",
        "yaml" | "yml" => "application/yaml",
        "rs" => "text/x-rust",
        "py" => "text/x-python",
        "ts" | "tsx" => "text/typescript",
        "js" | "jsx" => "text/javascript",
        _ => return None,
    };
    if sample.contains(&0) || std::str::from_utf8(sample).is_err() {
        return None;
    }
    Some(("document", mime))
}

/// Convenience wrapper for in-memory clipboard/pasted bytes with a synthetic filename.
#[must_use]
pub fn detect_mime_from_bytes(name: &str, data: &[u8]) -> Option<(&'static str, &'static str)> {
    detect_mime_with_path(Path::new(name), data)
}

/// Re-validates every attachment in a draft against `binding` before upload or submit.
///
/// # Errors
/// Returns the first [`AttachmentValidationError`] violated by the draft.
pub fn validate_attachments_for_binding(
    items: &[AttachmentItem],
    binding: &CatalogBinding,
) -> Result<(), AttachmentValidationError> {
    if items.len() > MAX_ATTACHMENTS {
        return Err(AttachmentValidationError::TooMany);
    }
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    for item in items {
        let count = counts.entry(item.kind).or_insert(0);
        *count = count.saturating_add(1);
        validate_item_against_binding(item, binding, *count)?;
    }
    Ok(())
}

pub(super) fn validate_item_against_binding(
    item: &AttachmentItem,
    binding: &CatalogBinding,
    modality_count: usize,
) -> Result<(), AttachmentValidationError> {
    let model = format!("{}/{}", binding.provider, binding.model);
    let declared_modality = binding
        .input_modalities
        .iter()
        .any(|m| m.eq_ignore_ascii_case(item.kind))
        || binding
            .modality_limits
            .iter()
            .any(|l| l.modality.eq_ignore_ascii_case(item.kind));
    if !declared_modality {
        return Err(AttachmentValidationError::ModalityUnsupported {
            model,
            modality: item.kind,
        });
    }
    let Some(limit) = binding
        .modality_limits
        .iter()
        .find(|l| l.modality.eq_ignore_ascii_case(item.kind))
    else {
        return Ok(());
    };
    if !limit.mime_types.is_empty()
        && !limit
            .mime_types
            .iter()
            .any(|m| m.eq_ignore_ascii_case(item.mime))
    {
        return Err(AttachmentValidationError::MimeNotAcceptedByModel {
            model,
            modality: item.kind,
            mime: item.mime.to_owned(),
        });
    }
    if let Some(max_bytes) = limit.max_bytes
        && item.bytes > max_bytes
    {
        return Err(AttachmentValidationError::TooLargeForModel {
            model,
            modality: item.kind,
            bytes: item.bytes,
            max_bytes,
        });
    }
    if let Some(max_count) = limit.max_count
        && usize::try_from(max_count).is_ok_and(|max| modality_count > max)
    {
        return Err(AttachmentValidationError::TooManyForModality {
            model,
            modality: item.kind,
            count: modality_count,
            max_count,
        });
    }
    Ok(())
}
