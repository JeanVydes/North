//! Pure composer input, staged attachment chips, and slash-command suggestions.

use crate::repl::state::{AttachmentStage, ReplState};
use terminalui::components::autocomplete::Autocomplete;
use terminalui::components::input::Input;
use terminalui::components::spinner::Spinner;
use terminalui::{Node, Stack, Text, TextStyle, Theme, node};

/// Builds the composer section including streaming spinner, attachment chips,
/// live suggestions, and the prompt input field.
#[must_use]
pub(super) fn build_composer(state: &ReplState, theme: &Theme) -> Node {
    let mut rows = Vec::new();
    if let Some(activity) = &state.activity_line {
        rows.push(node(
            "activity-line",
            Text::new(format!("· {activity}")).with_style(TextStyle::default().fg(theme.muted)),
        ));
    }
    if let Some(exec) = &state.execution {
        let label = format!("{} ({})", exec.phase.label(), exec.execution_id);
        let status_node = if state.config.ui.reduced_motion {
            node(
                "exec-status",
                Text::new(format!("● {label}")).with_style(TextStyle::default().fg(theme.accent)),
            )
        } else {
            node("exec-status", Spinner::new().with_label(label))
        };
        rows.push(status_node);
    }
    if !state.attachments.is_empty() {
        let chips = state
            .attachments
            .iter()
            .map(|att| {
                let att_stage = match &att.stage {
                    AttachmentStage::Staged => "staged",
                    AttachmentStage::Uploading { .. } => "uploading",
                    AttachmentStage::Uploaded { .. } => "uploaded",
                    AttachmentStage::Failed { .. } => "failed",
                };
                let name = att
                    .path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("file");
                format!("[{name} · {} · {att_stage}]", att.mime)
            })
            .collect::<Vec<_>>()
            .join(" ");
        rows.push(node(
            "attachments-bar",
            Text::new(chips).with_style(TextStyle::default().fg(theme.accent)),
        ));
    }
    if !state.suggestions.is_empty() && state.composer.trim_start().starts_with('/') {
        let items: Vec<String> = state
            .suggestions
            .iter()
            .take(5)
            .map(|s| format!("{} — {}", s.value, s.detail))
            .collect();
        let mut auto = Autocomplete::new(items);
        auto.set_value(state.composer.clone());
        auto.state.open = true;
        auto.state.highlight = state
            .selected_suggestion
            .min(state.suggestions.len().saturating_sub(1));
        rows.push(node("composer-autocomplete", auto));
    }
    let mut input = Input::new().with_placeholder("Message North or type /help");
    input.set_value(state.composer.clone());
    rows.push(node("composer-input", input));
    node("composer", Stack::vertical().children(rows))
}
