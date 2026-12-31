//! Ordered multimodal draft submission with pre-upload capability re-validation.

use super::commands;
use crate::repl::client::ReplClient;
use crate::repl::precedence::resolve_selection;
use crate::repl::state::{
    ActiveOverlay, MessageVisibility, ReplState, SubmissionPart, TranscriptEntry, TranscriptRole,
    validate_attachments_for_binding,
};
use std::fmt::Write as _;

/// Processes the currently staged [`ComposerDraft`](crate::repl::state::ComposerDraft),
/// preserving exact inline order of text and attachments (including attachment-only prompts).
///
/// Re-validates every attachment against the active model binding before uploading anything.
/// Restores the draft intact on validation, upload, or submit failure so nothing is lost.
pub async fn handle_submit_draft(client: &mut Option<ReplClient>, state: &mut ReplState) {
    let mut draft = state.composer_take_submission();
    let Some(conn) = client.as_mut() else {
        state.composer_restore_draft(draft);
        state.set_toast("not connected to a North daemon");
        return;
    };
    let Some(conv_id) = state.conversation.conversation_id.clone() else {
        state.composer_restore_draft(draft);
        state.set_toast("no active conversation");
        return;
    };
    let Some(catalog) = state.catalog.as_ref() else {
        state.composer_restore_draft(draft);
        state.set_toast("server catalog unavailable");
        return;
    };
    let selection = match resolve_selection(&state.layers, catalog) {
        Ok(eff) => eff,
        Err(err) => {
            state.composer_restore_draft(draft);
            state.overlay = ActiveOverlay::Notice {
                title: "Cannot Send".to_owned(),
                message: err.to_string(),
            };
            return;
        }
    };
    let snapshot_atts: Vec<_> = draft.attachments().into_iter().cloned().collect();
    if let Err(err) = validate_attachments_for_binding(&snapshot_atts, &selection.binding) {
        state.composer_restore_draft(draft);
        state.overlay = ActiveOverlay::Notice {
            title: "Attachment Rejected".to_owned(),
            message: err.to_string(),
        };
        return;
    }
    for att in draft.attachments_mut() {
        if let Err(err) = conn.upload_staged_attachment(att).await {
            state.composer_restore_draft(draft);
            state.set_toast(format!("upload failed: {err}"));
            return;
        }
    }
    let parts = draft.to_submission_parts();
    let delivery = state.config.session.delivery;
    match conn
        .submit_prompt_parts(&conv_id, &selection, &parts, delivery)
        .await
    {
        Ok(receipt) => {
            draft.mark_attachments_persisted();
            let mut summary = String::new();
            for part in draft.to_submission_parts() {
                match part {
                    SubmissionPart::Text(t) => summary.push_str(&t),
                    SubmissionPart::Attachment(item) => {
                        if !summary.is_empty() && !summary.ends_with('\n') {
                            summary.push(' ');
                        }
                        let _ = write!(
                            summary,
                            "[{} · {} · {}]",
                            item.display_name(),
                            item.mime,
                            item.stage_label()
                        );
                    }
                }
            }
            state.push_entry(TranscriptEntry {
                id: format!("user-{}", state.transcript.len()),
                role: TranscriptRole::User,
                visibility: MessageVisibility::UserVisible,
                text: summary,
                reasoning: Vec::new(),
                tool_call_ids: Vec::new(),
            });
            commands::apply_submit_receipt(state, receipt);
        }
        Err(err) => {
            state.composer_restore_draft(draft);
            state.set_toast(format!("send failed: {err}"));
        }
    }
}
