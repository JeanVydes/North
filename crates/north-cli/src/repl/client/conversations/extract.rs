//! Extract concise tool summaries and edit/write diffs from committed tool call arguments.

use crate::repl::state::{ReplState, TranscriptEntry, TranscriptRole};
use serde::Deserialize;

/// Extracted display metadata and optional diff text from one tool call.
#[derive(Default)]
pub(super) struct ToolCallMeta {
    pub(super) summary: String,
    pub(super) old_text: Option<String>,
    pub(super) new_text: Option<String>,
}

#[derive(Deserialize)]
struct EditItem {
    #[serde(default)]
    old: Option<String>,
    #[serde(default)]
    new: Option<String>,
}

#[derive(Deserialize)]
struct EditArgs {
    #[serde(default)]
    path: String,
    #[serde(default)]
    edits: Vec<EditItem>,
    #[serde(default)]
    old: Option<String>,
    #[serde(default)]
    new: Option<String>,
}

#[derive(Deserialize)]
struct WriteArgs {
    #[serde(default)]
    path: String,
    #[serde(default)]
    content: Option<String>,
}

#[derive(Deserialize)]
struct ReadArgs {
    #[serde(default)]
    path: String,
}

#[derive(Deserialize)]
struct SearchArgs {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    directory: Option<String>,
}

#[derive(Deserialize)]
struct ShellArgs {
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    action: Option<String>,
}

/// Parses known tool argument shapes (`edit`, `write`, `read`, `search`, `shell`)
/// using typed deserialization over the encoded `norte_core::ToolCallPart` payload.
#[allow(
    clippy::disallowed_types,
    clippy::disallowed_methods,
    reason = "decodes Norte SDK ToolCallPart::arguments into typed per-tool DTOs at boundary"
)]
pub(super) fn extract_tool_meta(name: &str, args: &serde_json::Value) -> ToolCallMeta {
    match name {
        "edit" => serde_json::from_value::<EditArgs>(args.clone())
            .map(from_edit)
            .unwrap_or_default(),
        "write" => serde_json::from_value::<WriteArgs>(args.clone())
            .map(|a| ToolCallMeta {
                summary: a.path,
                old_text: a.content.as_ref().map(|_| String::new()),
                new_text: a.content,
            })
            .unwrap_or_default(),
        "read" => serde_json::from_value::<ReadArgs>(args.clone())
            .map(|a| ToolCallMeta {
                summary: a.path,
                ..ToolCallMeta::default()
            })
            .unwrap_or_default(),
        "search" => serde_json::from_value::<SearchArgs>(args.clone())
            .map(|a| ToolCallMeta {
                summary: [a.name, a.content, a.directory]
                    .into_iter()
                    .flatten()
                    .find(|s| !s.is_empty())
                    .unwrap_or_default(),
                ..ToolCallMeta::default()
            })
            .unwrap_or_default(),
        "shell" => serde_json::from_value::<ShellArgs>(args.clone())
            .map(|a| ToolCallMeta {
                summary: [a.command, a.action]
                    .into_iter()
                    .flatten()
                    .find(|s| !s.is_empty())
                    .unwrap_or_default(),
                ..ToolCallMeta::default()
            })
            .unwrap_or_default(),
        _ => ToolCallMeta::default(),
    }
}

fn from_edit(args: EditArgs) -> ToolCallMeta {
    let mut olds = Vec::new();
    let mut news = Vec::new();
    for item in args.edits {
        if let (Some(old), Some(new)) = (item.old, item.new) {
            olds.push(old);
            news.push(new);
        }
    }
    let (old_text, new_text) = if olds.is_empty() {
        match (args.old, args.new) {
            (Some(old), Some(new)) => (Some(old), Some(new)),
            _ => (None, None),
        }
    } else {
        (Some(olds.join("\n---\n")), Some(news.join("\n---\n")))
    };
    ToolCallMeta {
        summary: args.path,
        old_text,
        new_text,
    }
}

/// Applies the local `/clear` watermark and re-interleaves client-local `System`
/// notices at their original server entry offsets.
pub(super) fn apply_cleared_and_notices(
    rebuilt: Vec<TranscriptEntry>,
    state: &mut ReplState,
) -> Vec<TranscriptEntry> {
    if rebuilt.len() < state.cleared_server_entries {
        state.cleared_server_entries = 0;
    }
    let skip = state.cleared_server_entries;
    if skip == 0 && state.local_notices.is_empty() {
        return rebuilt;
    }
    let mut merged = Vec::with_capacity(rebuilt.len().saturating_add(state.local_notices.len()));
    let mut remaining: Vec<bool> = vec![true; state.local_notices.len()];
    for (idx, item) in rebuilt.into_iter().enumerate() {
        for (n_idx, (pos, notice)) in state.local_notices.iter().enumerate() {
            if remaining.get(n_idx).copied().unwrap_or(false) && *pos == idx {
                merged.push(notice.clone());
                if let Some(flag) = remaining.get_mut(n_idx) {
                    *flag = false;
                }
            }
        }
        if idx >= skip {
            merged.push(item);
        }
    }
    for (n_idx, (_, notice)) in state.local_notices.iter().enumerate() {
        if remaining.get(n_idx).copied().unwrap_or(false) && notice.role == TranscriptRole::System {
            merged.push(notice.clone());
        }
    }
    merged
}
