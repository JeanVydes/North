//! Tests for visual-only composer chips, multiline/undo/selection semantics, and multimodal checks.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use north_cli::repl::config::ReplConfig;
use north_cli::repl::input::{ReplAction, handle_key, handle_paste};
use north_cli::repl::precedence::{CatalogBinding, CatalogModalityLimit, ReasoningCapsView};
use north_cli::repl::state::{
    AttachmentItem, AttachmentStage, AttachmentValidationError, DraftSegment, ReplState,
    SubmissionPart, TEXT_CHIP_THRESHOLD, detect_mime_with_path, stage_attachment,
    stage_attachment_bytes, validate_attachments_for_binding,
};
use north_cli::repl::ui::render_state;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use std::path::Path;

const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
const PDF: &[u8] = b"%PDF-1.7\n";

fn binding_with(modalities: Vec<&str>, limits: Vec<CatalogModalityLimit>) -> CatalogBinding {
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

fn buffer_text(buf: &Buffer, area: Rect) -> String {
    let mut out = String::new();
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            if let Some(cell) = buf.cell((x, y)) {
                out.push_str(cell.symbol());
            }
        }
        out.push('\n');
    }
    out
}

#[test]
fn paste_threshold_is_strictly_above_64_chars() {
    let mut state = ReplState::new(ReplConfig::default());
    let exact_64 = "a".repeat(TEXT_CHIP_THRESHOLD);
    assert!(!state.composer_paste_text(&exact_64));
    assert_eq!(state.draft.chip_spans().len(), 0);
    assert_eq!(state.composer, exact_64);

    let mut state2 = ReplState::new(ReplConfig::default());
    let len_65 = "é".repeat(TEXT_CHIP_THRESHOLD + 1);
    assert!(state2.composer_paste_text(&len_65));
    assert_eq!(state2.draft.chip_spans().len(), 1);
    // Underlying plain text stays exact verbatim UTF-8 with zero chip markers.
    assert_eq!(state2.draft.expanded_text(), len_65);
    assert_eq!(state2.composer, len_65);
}

#[test]
fn multiline_intermediate_chip_cursor_selection_delete_and_undo_redo() {
    let mut state = ReplState::new(ReplConfig::default());
    state.composer_insert_str("head\n");
    let big = format!("{}\n{}", "x".repeat(40), "y".repeat(40));
    assert!(state.composer_paste_text(&big));
    state.composer_insert_str("\ntail");

    let expected = format!("head\n{big}\ntail");
    assert_eq!(state.composer, expected);
    assert_eq!(state.draft.chip_spans().len(), 1);

    // Move left past "tail\n" (5 chars) -> lands at chip end; one more Left jumps whole chip!
    for _ in 0..5 {
        assert!(state.composer_move_left());
    }
    let chip = state.draft.chip_spans()[0].clone();
    assert_eq!(state.draft.cursor(), chip.end);
    assert!(state.composer_move_left());
    assert_eq!(state.draft.cursor(), chip.start);
    // Right jumps whole chip forward again.
    assert!(state.composer_move_right());
    assert_eq!(state.draft.cursor(), chip.end);

    // Backspace deletes the ENTIRE chip atomically in one step.
    assert!(state.composer_backspace());
    assert_eq!(state.draft.chip_spans().len(), 0);
    assert_eq!(state.composer, "head\n\ntail");

    // Undo restores the whole chip and cursor; redo deletes it again.
    assert!(state.composer_undo());
    assert_eq!(state.draft.chip_spans().len(), 1);
    assert_eq!(state.composer, expected);
    assert!(state.composer_redo());
    assert_eq!(state.draft.chip_spans().len(), 0);
    assert_eq!(state.composer, "head\n\ntail");

    // Undo again, then select across partial chip boundary and delete atomically.
    assert!(state.composer_undo());
    state.composer_select_all();
    assert!(state.composer_backspace());
    assert!(state.draft.is_empty());
    assert_eq!(state.composer, "");
}

#[test]
fn ordered_multimodal_and_attachment_only_submission() -> Result<(), Box<dyn std::error::Error>> {
    let mut state = ReplState::new(ReplConfig::default());
    let img = stage_attachment_bytes("clip.png", PNG.to_vec(), 0, None)?;
    let pdf = stage_attachment_bytes("doc.pdf", PDF.to_vec(), 1, None)?;

    state.composer_insert_str("look ");
    state.composer_insert_attachment(img);
    state.composer_insert_str(" and ");
    state.composer_insert_attachment(pdf);

    let parts = state.draft.to_submission_parts();
    assert_eq!(parts.len(), 4);
    assert!(matches!(&parts[0], SubmissionPart::Text(t) if t == "look "));
    assert!(matches!(&parts[1], SubmissionPart::Attachment(a) if a.mime == "image/png"));
    assert!(matches!(&parts[2], SubmissionPart::Text(t) if t == " and "));
    assert!(matches!(&parts[3], SubmissionPart::Attachment(a) if a.mime == "application/pdf"));
    assert_eq!(state.composer, "look  and ");

    // Enter with inline attachments returns SubmitDraft instead of losing attachment order.
    let act = handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    );
    assert_eq!(act, ReplAction::SubmitDraft);
    assert_eq!(state.draft.attachments().len(), 2);

    // Attachment-only draft is submittable even with empty plain text!
    state.composer_clear();
    let solo = stage_attachment_bytes("solo.pdf", PDF.to_vec(), 0, None)?;
    state.composer_insert_attachment(solo);
    assert!(state.composer_has_submittable_content());
    assert_eq!(
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
        ),
        ReplAction::SubmitDraft
    );
    let solo_parts = state.draft.to_submission_parts();
    assert_eq!(solo_parts.len(), 1);
    assert!(matches!(&solo_parts[0], SubmissionPart::Attachment(a) if a.mime == "application/pdf"));
    Ok(())
}

#[test]
fn mime_sniffing_and_capability_limits_reject_explicitly() -> Result<(), Box<dyn std::error::Error>>
{
    assert_eq!(
        detect_mime_with_path(Path::new("notes.md"), b"# hello\n"),
        Some(("document", "text/markdown"))
    );
    assert_eq!(
        detect_mime_with_path(Path::new("fake.txt"), b"bad\0binary"),
        None
    );
    assert_eq!(
        detect_mime_with_path(Path::new("clip.wav"), b"RIFF1234WAVEfmt "),
        Some(("audio", "audio/wav"))
    );
    assert_eq!(
        detect_mime_with_path(Path::new("clip.mp4"), b"\0\0\0\x18ftypisom"),
        Some(("video", "video/mp4"))
    );

    let strict = binding_with(
        vec!["text", "image"],
        vec![CatalogModalityLimit {
            modality: "image".to_owned(),
            mime_types: vec!["image/png".to_owned()],
            max_bytes: Some(16),
            max_count: Some(1),
        }],
    );
    let ok_png = stage_attachment(Path::new("a.png"), &PNG, 8, 0, Some(&strict))?;
    let mut bad_size = ok_png.clone();
    bad_size.bytes = 64;
    assert!(matches!(
        validate_attachments_for_binding(&[bad_size], &strict),
        Err(AttachmentValidationError::TooLargeForModel { max_bytes: 16, .. })
    ));
    let jpeg = stage_attachment(Path::new("a.jpg"), &[0xFF, 0xD8, 0xFF, 0xE0], 4, 0, None)?;
    assert!(matches!(
        validate_attachments_for_binding(&[jpeg], &strict),
        Err(AttachmentValidationError::MimeNotAcceptedByModel { .. })
    ));
    assert!(matches!(
        validate_attachments_for_binding(&[ok_png.clone(), ok_png], &strict),
        Err(AttachmentValidationError::TooManyForModality { max_count: 1, .. })
    ));
    let pdf = stage_attachment(Path::new("a.pdf"), PDF, 9, 0, None)?;
    // Model switch validation rejects unsupported document before upload.
    assert!(matches!(
        validate_attachments_for_binding(&[pdf], &strict),
        Err(AttachmentValidationError::ModalityUnsupported {
            modality: "document",
            ..
        })
    ));
    Ok(())
}

#[test]
fn tabs_isolate_chips_and_visual_render_shows_pills() -> Result<(), Box<dyn std::error::Error>> {
    let mut state = ReplState::new(ReplConfig::default());
    state.register_initial_tab("conv-1".to_owned(), "one".to_owned());
    let long = format!("{}\n{}", "a".repeat(35), "b".repeat(35));
    let _ = handle_paste(&mut state, &long);
    let mut pdf = stage_attachment_bytes("spec.pdf", PDF.to_vec(), 0, None)?;
    pdf.stage = AttachmentStage::Staged;
    state.composer_insert_attachment(pdf);

    let area = Rect::new(0, 0, 120, 24);
    let mut buf = Buffer::empty(area);
    render_state(&state, area, &mut buf);
    let rendered = buffer_text(&buf, area);
    assert!(rendered.contains("paste 2L · 71ch"), "{rendered}");
    assert!(rendered.contains("spec.pdf · application/pdf · local"));
    assert!(!state.composer.contains("paste 2L"));
    assert_eq!(state.draft.segments().len(), 2);
    assert!(matches!(state.draft.segments()[0], DraftSegment::Chip(_)));
    let _ = state.open_or_focus_tab("conv-2".to_owned(), "two".to_owned(), None);
    assert!(state.draft.is_empty());
    assert_eq!(state.attachments.len(), 0);
    assert!(state.switch_to_tab(0));
    assert_eq!(state.draft.chip_spans().len(), 2);
    assert_eq!(state.attachments.len(), 1);
    let _: AttachmentItem = state.draft.attachments()[0].clone();
    Ok(())
}

#[test]
fn slash_command_preserves_attachments_and_stage_transitions_plus_plain_replace()
-> Result<(), Box<dyn std::error::Error>> {
    let enter =
        |s: &mut ReplState| handle_key(s, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let mut state = ReplState::new(ReplConfig::default());
    let mut img = stage_attachment_bytes("a.png", PNG.to_vec(), 0, None)?;
    assert_eq!(img.stage_label(), "local");
    img.stage = AttachmentStage::Uploaded {
        blob_id: "deadbeef".to_owned(),
    };
    assert_eq!(img.stage_label(), "uploaded");
    state.composer_insert_attachment(img);
    state.composer_insert_str("/model fast");
    assert_eq!(
        enter(&mut state),
        ReplAction::Submit("/model fast".to_owned())
    );
    assert_eq!(
        (state.draft.attachments().len(), state.composer.as_str()),
        (1, "")
    );
    state.draft.mark_attachments_persisted();
    assert_eq!(state.draft.attachments()[0].stage_label(), "persisted");
    state.composer_clear();
    state.composer_insert_str("hi ");
    state.composer_insert_attachment(stage_attachment_bytes("b.png", PNG.to_vec(), 0, None)?);
    state.composer_insert_str("@foo");
    state.composer_replace_range(3, 7, "@src/main.rs ");
    assert_eq!(
        (state.composer.as_str(), state.draft.attachments().len()),
        ("hi @src/main.rs ", 1)
    );
    state.composer_clear();
    state.composer_insert_attachment(stage_attachment_bytes("c.png", PNG.to_vec(), 0, None)?);
    state.composer_insert_str("/bogus");
    assert_eq!(enter(&mut state), ReplAction::Submit("/bogus".to_owned()));
    assert_eq!(state.draft.attachments().len(), 1);
    state.composer_clear();
    state.composer_insert_str("abcd");
    assert!(state.composer_select_left() && state.composer_select_right());
    assert!(state.draft.selection_range().is_none() && state.composer_move_left());
    assert!(state.draft.selection_range().is_none());
    Ok(())
}
