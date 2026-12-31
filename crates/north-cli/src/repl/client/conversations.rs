//! Typed wrappers for `north.conversations.{create,list,read}@0.2.0`.

mod extract;

use super::connection::{ReplClient, ReplClientError};
use super::wire::{
    CreateConversationInput, CreatedConversationWire, ListConversationsInput,
    ListedConversationsWire, ProvenanceWire, ReadConversationInput, ReadConversationWire,
    VisibilityWire,
};
use crate::repl::state::{
    ConversationSummary, MessageVisibility, ReasoningBlock, ReplState, ToolCardStatus,
    TranscriptEntry, TranscriptRole,
};
use norte_core::{MediaKind, Part, ReasoningVisibility};
use std::collections::BTreeMap;
use std::fmt::Write as _;

impl ReplClient {
    /// Creates a new conversation via `north.conversations.create@0.2.0`.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on failure or denial.
    pub async fn create_conversation(&mut self, name: &str) -> Result<String, ReplClientError> {
        let out: CreatedConversationWire = self
            .invoke_sync(
                "north.conversations.create",
                "0.2.0",
                CreateConversationInput { name },
            )
            .await?;
        Ok(out.conversation)
    }

    /// Lists all persisted conversations via paginated `north.conversations.list@0.2.0`
    /// ordered newest-first (`UUIDv7` descending).
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on failure or denial.
    pub async fn list_conversations(
        &mut self,
    ) -> Result<Vec<ConversationSummary>, ReplClientError> {
        let mut after: Option<String> = None;
        let mut all = Vec::new();
        for _ in 0..64 {
            let out: ListedConversationsWire = self
                .invoke_sync(
                    "north.conversations.list",
                    "0.2.0",
                    ListConversationsInput { after, limit: 64 },
                )
                .await?;
            for item in out.conversations {
                if !item.unavailable {
                    all.push(ConversationSummary {
                        id: item.conversation,
                        name: item.name.unwrap_or_else(|| "repl".to_owned()),
                    });
                }
            }
            match out.next {
                Some(cursor) if !cursor.is_empty() => after = Some(cursor),
                _ => break,
            }
        }
        all.reverse();
        Ok(all)
    }

    /// Reads committed entries via `north.conversations.read@0.2.0`, preserving visibility rules.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on failure or denial.
    pub async fn read_conversation(
        &mut self,
        conversation: &str,
    ) -> Result<Vec<TranscriptEntry>, ReplClientError> {
        let mut scratch = ReplState::new(crate::repl::config::ReplConfig::default());
        self.sync_conversation(&mut scratch, conversation, true)
            .await?;
        Ok(scratch.transcript)
    }

    /// Synchronizes canonical conversation history and tool metadata into `state`.
    ///
    /// When `replace_transcript` is `true`, rebuilds `state.transcript` in exact
    /// canonical `sequence` order while preserving expanded reasoning state.
    /// When `false`, only enriches `state.tools` (summaries, diffs, and outputs)
    /// so active streaming turns remain smooth.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on failure or denial.
    #[allow(
        clippy::too_many_lines,
        reason = "single chronological pass extracting messages, reasoning, tool calls, diffs, and outputs"
    )]
    pub async fn sync_conversation(
        &mut self,
        state: &mut ReplState,
        conversation: &str,
        replace_transcript: bool,
    ) -> Result<bool, ReplClientError> {
        let mut snapshot = None;
        let mut after = None;
        let mut all_entries = Vec::new();
        for _ in 0..64 {
            let out: ReadConversationWire = self
                .invoke_sync(
                    "north.conversations.read",
                    "0.2.0",
                    ReadConversationInput {
                        conversation,
                        snapshot: snapshot.clone(),
                        after,
                        limit: Some(256),
                    },
                )
                .await?;
            if snapshot.is_none() {
                snapshot = out.snapshot;
            }
            all_entries.extend(out.entries);
            match out.next {
                Some(cursor) => after = Some(cursor),
                None => break,
            }
        }

        let prev_tools = state.tools.clone();
        let prev_activity = state.activity_line.clone();
        let mut prev_expanded: BTreeMap<(String, u32), bool> = BTreeMap::new();
        for entry in &state.transcript {
            for block in &entry.reasoning {
                prev_expanded.insert((entry.id.clone(), block.index), block.expanded);
            }
        }

        let mut rebuilt = Vec::with_capacity(all_entries.len());
        for entry in all_entries {
            let (role, visibility) = match entry.provenance {
                ProvenanceWire::User => (TranscriptRole::User, MessageVisibility::UserVisible),
                ProvenanceWire::Model => {
                    (TranscriptRole::Assistant, MessageVisibility::UserVisible)
                }
                ProvenanceWire::Extension { visibility, .. } => {
                    let vis = match visibility {
                        VisibilityWire::UserVisible => MessageVisibility::UserVisible,
                        VisibilityWire::ActivityOnly => MessageVisibility::ActivityOnly,
                        VisibilityWire::Internal => MessageVisibility::Internal,
                    };
                    (TranscriptRole::Extension, vis)
                }
                ProvenanceWire::Other => (TranscriptRole::System, MessageVisibility::Internal),
            };
            let entry_id = format!("seq-{}", entry.sequence);
            let mut text = String::new();
            let mut reasoning = Vec::new();
            let mut r_idx: u32 = 0;
            let mut tool_ids = Vec::new();

            for part in entry.message.parts {
                match part {
                    Part::Text(t) => text.push_str(&t.text),
                    Part::Reasoning(r) => {
                        if matches!(
                            r.visibility,
                            ReasoningVisibility::Full | ReasoningVisibility::Summary
                        ) && !r.text.is_empty()
                        {
                            let expanded = prev_expanded
                                .get(&(entry_id.clone(), r_idx))
                                .copied()
                                .unwrap_or(state.reasoning_expanded_default);
                            reasoning.push(ReasoningBlock {
                                index: r_idx,
                                text: r.text,
                                is_summary: matches!(r.visibility, ReasoningVisibility::Summary),
                                expanded,
                            });
                            r_idx = r_idx.saturating_add(1);
                        }
                    }
                    Part::Media(m) => {
                        let label = match m.kind {
                            MediaKind::Image => "image",
                            MediaKind::Document => "document",
                            _ => "media",
                        };
                        if !text.is_empty() && !text.ends_with('\n') {
                            text.push('\n');
                        }
                        let _ = write!(text, "[{label} · {}]", m.mime.as_str());
                    }
                    Part::ToolCall(tc) => {
                        let call_id = tc.call_id.to_string();
                        let name = tc.name.as_str().to_owned();
                        let meta = extract::extract_tool_meta(&name, &tc.arguments);
                        let card = state.ensure_tool_card(call_id.clone(), name);
                        if !meta.summary.is_empty() {
                            card.summary = meta.summary;
                        }
                        if card.old_text.is_none() {
                            card.old_text = meta.old_text;
                        }
                        if card.new_text.is_none() {
                            card.new_text = meta.new_text;
                        }
                        tool_ids.push(call_id);
                    }
                    Part::ToolResult(tr) => {
                        let call_id = tr.call_id.to_string();
                        let mut result_text = String::new();
                        for inner in tr.parts {
                            if let Part::Text(t) = inner {
                                result_text.push_str(&t.text);
                            }
                        }
                        let card = state.ensure_tool_card(call_id, "tool".to_owned());
                        if !matches!(
                            card.status,
                            ToolCardStatus::DisclosureDenied | ToolCardStatus::Cancelled
                        ) {
                            card.status = if tr.is_error {
                                ToolCardStatus::Failed
                            } else {
                                ToolCardStatus::Completed
                            };
                        }
                        if card.output.is_empty() && !result_text.is_empty() {
                            for line in result_text.lines().take(200) {
                                card.output.push(crate::repl::state::ToolStreamLine {
                                    is_stderr: tr.is_error,
                                    text: line.to_owned(),
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }

            if replace_transcript && visibility == MessageVisibility::UserVisible {
                if !text.is_empty() || !reasoning.is_empty() {
                    rebuilt.push(TranscriptEntry {
                        id: entry_id,
                        role,
                        visibility,
                        text,
                        reasoning,
                        tool_call_ids: tool_ids.clone(),
                    });
                }
                for call_id in tool_ids {
                    rebuilt.push(TranscriptEntry {
                        id: call_id.clone(),
                        role: TranscriptRole::Tool,
                        visibility: MessageVisibility::UserVisible,
                        text: String::new(),
                        reasoning: Vec::new(),
                        tool_call_ids: vec![call_id],
                    });
                }
            } else if replace_transcript && visibility == MessageVisibility::ActivityOnly {
                state.activity_line = Some(text);
            }
        }

        let mut changed = state.tools != prev_tools || state.activity_line != prev_activity;
        if replace_transcript {
            let merged = extract::apply_cleared_and_notices(rebuilt, state);
            if state.transcript != merged {
                state.transcript = merged;
                changed = true;
            }
        }
        Ok(changed)
    }
}
