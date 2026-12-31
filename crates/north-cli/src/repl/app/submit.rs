//! Ordered multimodal draft submission with pre-upload capability re-validation.

use super::commands;
use crate::repl::client::ReplClient;
use crate::repl::precedence::resolve_selection;
use crate::repl::state::{
    ActiveOverlay, AttachmentStage, MessageVisibility, ReplState, SubmissionPart, TranscriptEntry,
    TranscriptRole, prepare_attachments_for_upload,
};
use std::collections::BTreeSet;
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
    let payloads = match prepare_attachments_for_upload(&snapshot_atts, &selection.binding) {
        Ok(list) => list,
        Err(err) => {
            state.composer_restore_draft(draft);
            state.overlay = ActiveOverlay::Notice {
                title: "Attachment Rejected".to_owned(),
                message: err.to_string(),
            };
            return;
        }
    };
    for (att, payload) in draft.attachments_mut().into_iter().zip(payloads) {
        if let Some(verified) = payload
            && let Err(err) = conn.upload_verified_attachment(att, &verified.bytes).await
        {
            state.composer_restore_draft(draft);
            state.set_toast(format!("upload failed: {err}"));
            return;
        }
    }
    let parts = draft.to_submission_parts();
    let uploaded_blobs: BTreeSet<String> = draft
        .attachments()
        .into_iter()
        .filter_map(|att| match &att.stage {
            AttachmentStage::Uploaded { blob_id } => Some(blob_id.clone()),
            _ => None,
        })
        .collect();
    let delivery = state.config.session.delivery;
    match conn
        .submit_prompt_parts(&conv_id, &selection, &parts, delivery)
        .await
    {
        Ok(receipt) => {
            for hex in uploaded_blobs {
                conn.release_uploaded_blob(&hex).await;
            }
            draft.mark_attachments_persisted();
            state.push_entry(TranscriptEntry {
                id: format!("user-{}", state.transcript.len()),
                role: TranscriptRole::User,
                visibility: MessageVisibility::UserVisible,
                text: format_submitted_summary(&draft),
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

fn format_submitted_summary(draft: &crate::repl::state::ComposerDraft) -> String {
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
    summary
}
