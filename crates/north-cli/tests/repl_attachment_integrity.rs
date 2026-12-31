//! Regression tests for N-108-01 (attachment TOCTOU) and N-108-02 (uploaded chip release queue).

use north_cli::repl::config::ReplConfig;
use north_cli::repl::precedence::{CatalogBinding, CatalogModalityLimit, ReasoningCapsView};
use north_cli::repl::state::{
    AttachmentStage, AttachmentValidationError, ReplState, prepare_attachments_for_upload,
    stage_attachment_file,
};
use north_domain::ArtifactId;
use tempfile::tempdir;

const PNG_HEADER: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
const JPEG_HEADER: [u8; 4] = [0xFF, 0xD8, 0xFF, 0xE0];

fn binding(modalities: Vec<&str>, limits: Vec<CatalogModalityLimit>) -> CatalogBinding {
    CatalogBinding {
        alias: "mm".to_owned(),
        provider: "acme".to_owned(),
        model: "vision".to_owned(),
        is_default: true,
        max_context: Some(128_000),
        input_modalities: modalities.into_iter().map(str::to_owned).collect(),
        modality_limits: limits,
        reasoning: ReasoningCapsView {
            supported: false,
            can_disable: true,
            efforts: Vec::new(),
            default_effort: None,
            supports_budget: false,
            max_budget: None,
        },
    }
}

fn pdf_binding(max_bytes: u64) -> CatalogBinding {
    binding(
        vec!["text", "document"],
        vec![CatalogModalityLimit {
            modality: "document".to_owned(),
            mime_types: vec!["application/pdf".to_owned()],
            max_bytes: Some(max_bytes),
            max_count: Some(4),
        }],
    )
}

fn png_bytes(fill: u8) -> Vec<u8> {
    let mut out = PNG_HEADER.to_vec();
    out.extend(std::iter::repeat_n(fill, 32));
    out
}

#[test]
fn size_change_between_staging_and_submit_is_rejected_and_preserves_draft()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempdir()?;
    let path = dir.path().join("doc.pdf");
    std::fs::write(&path, b"%PDF-1.7\nsmall\n%%EOF\n")?;

    let model = pdf_binding(1024);
    let item = stage_attachment_file(&path, 0, Some(&model))?;
    let mut state = ReplState::new(ReplConfig::default());
    state.composer_insert_str("review ");
    state.composer_insert_attachment(item);

    // Replace with a larger PDF exceeding the model limit after staging.
    let mut bigger = b"%PDF-1.7\n".to_vec();
    bigger.extend(std::iter::repeat_n(b'x', 2048));
    std::fs::write(&path, bigger)?;

    let draft = state.composer_take_submission();
    let snapshot: Vec<_> = draft.attachments().into_iter().cloned().collect();
    let err = prepare_attachments_for_upload(&snapshot, &model)
        .expect_err("size change must be rejected before upload");
    assert!(
        matches!(err, AttachmentValidationError::ModifiedSinceStaged { .. }),
        "unexpected error: {err:?}"
    );
    state.composer_restore_draft(draft);
    assert_eq!(state.draft.attachments().len(), 1);
    assert_eq!(state.composer, "review ");
    Ok(())
}

#[test]
fn mime_and_binary_changes_between_staging_and_submit_are_rejected()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempdir()?;
    let path = dir.path().join("img.png");
    std::fs::write(&path, png_bytes(1))?;

    let model = binding(
        vec!["text", "image"],
        vec![CatalogModalityLimit {
            modality: "image".to_owned(),
            mime_types: vec!["image/png".to_owned(), "image/jpeg".to_owned()],
            max_bytes: Some(4096),
            max_count: Some(4),
        }],
    );
    let item = stage_attachment_file(&path, 0, Some(&model))?;

    // Overwrite PNG with JPEG bytes.
    std::fs::write(&path, JPEG_HEADER)?;
    let err = prepare_attachments_for_upload(std::slice::from_ref(&item), &model)
        .expect_err("MIME change must be rejected");
    assert!(matches!(
        err,
        AttachmentValidationError::ModifiedSinceStaged { .. }
    ));

    // Overwrite with unsupported binary bytes.
    std::fs::write(&path, b"\x00\x01\x02\x03garbage")?;
    let err2 =
        prepare_attachments_for_upload(&[item], &model).expect_err("invalid MIME must be rejected");
    assert!(matches!(
        err2,
        AttachmentValidationError::ModifiedSinceStaged { .. }
    ));
    Ok(())
}

#[test]
fn same_size_same_mime_content_change_is_rejected_by_digest()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempdir()?;
    let path = dir.path().join("shot.png");
    let original = png_bytes(0x11);
    let tampered = png_bytes(0x22);
    assert_eq!(original.len(), tampered.len());
    std::fs::write(&path, &original)?;

    let model = binding(vec!["text", "image"], Vec::new());
    let item = stage_attachment_file(&path, 0, Some(&model))?;
    assert_eq!(item.digest, ArtifactId::of(&original).to_string());

    // Unchanged file yields the exact validated bytes buffer.
    let ok = prepare_attachments_for_upload(std::slice::from_ref(&item), &model)?;
    let verified = ok[0].as_ref().expect("payload must be returned");
    assert_eq!(verified.bytes, original);

    // Same size and PNG magic bytes, different body -> digest mismatch!
    std::fs::write(&path, &tampered)?;
    let err = prepare_attachments_for_upload(&[item], &model)
        .expect_err("content digest mismatch must be rejected");
    assert!(matches!(
        err,
        AttachmentValidationError::ModifiedSinceStaged { .. }
    ));
    Ok(())
}

#[test]
fn model_switch_revalidates_freshly_read_bytes_before_upload()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempdir()?;
    let path = dir.path().join("spec.pdf");
    std::fs::write(&path, b"%PDF-1.7\n1234567890\n%%EOF\n")?;

    let loose = pdf_binding(1024);
    let tight = pdf_binding(8);
    let item = stage_attachment_file(&path, 0, Some(&loose))?;
    let err = prepare_attachments_for_upload(&[item], &tight)
        .expect_err("tighter model limit must reject upload");
    assert!(matches!(
        err,
        AttachmentValidationError::TooLargeForModel { max_bytes: 8, .. }
    ));
    Ok(())
}

#[test]
fn deleting_uploaded_chip_queues_release_only_when_last_ref_removed_and_resets_undo()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempdir()?;
    let path = dir.path().join("a.png");
    let data = png_bytes(0x55);
    std::fs::write(&path, &data)?;
    let hex = ArtifactId::of(&data).to_string();

    let mut first = stage_attachment_file(&path, 0, None)?;
    first.stage = AttachmentStage::Uploaded {
        blob_id: hex.clone(),
    };
    let second = first.clone();

    let mut state = ReplState::new(ReplConfig::default());
    state.composer_insert_attachment(first);
    state.composer_insert_attachment(second);

    // Removing one of two duplicate chips must NOT queue release yet.
    assert!(state.composer_backspace());
    assert_eq!(state.pending_blob_releases, Vec::<String>::new());

    // Removing the last chip referencing `hex` queues release AND resets undo snapshot.
    assert!(state.composer_backspace());
    assert_eq!(state.pending_blob_releases, vec![hex.clone()]);

    // Undo restores the chip as `Staged`, NOT pointing at the released blob.
    assert!(state.composer_undo());
    let restored = state.draft.attachments();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].stage, AttachmentStage::Staged);

    // Taking submission does NOT spuriously queue a release before submit runs.
    state.pending_blob_releases.clear();
    let mut item = stage_attachment_file(&path, 0, None)?;
    item.stage = AttachmentStage::Uploaded { blob_id: hex };
    state.composer_clear();
    state.pending_blob_releases.clear();
    state.composer_insert_attachment(item);
    let _taken = state.composer_take_submission();
    assert_eq!(state.pending_blob_releases, Vec::<String>::new());
    Ok(())
}
