//! Pure modal overlays: command palette, help dialog, diff viewer, notices, and toasts.

use crate::repl::command::command_items;
use crate::repl::state::{ActiveOverlay, ReplState};
use terminalui::components::commandpalette::{Command, CommandPalette};
use terminalui::components::dialog::Dialog;
use terminalui::components::diff::{DiffMode, DiffView};
use terminalui::components::toast::{Toast, ToastKind};
use terminalui::{Node, Text, TextStyle, node};

/// Builds the active overlay node, if any.
#[must_use]
pub(super) fn build_overlay(state: &ReplState) -> Option<Node> {
    match &state.overlay {
        ActiveOverlay::None => None,
        ActiveOverlay::Palette { selected, .. } => {
            let cmds: Vec<Command> = command_items()
                .iter()
                .map(|item| Command::new(item.name).detail(item.summary))
                .collect();
            let mut palette = CommandPalette::new(cmds);
            palette.state.open = true;
            palette.state.highlight = *selected;
            Some(node("overlay-palette", palette))
        }
        ActiveOverlay::Help => {
            let mut lines = vec![node(
                "help-title",
                Text::new("North REPL Commands").with_style(TextStyle::default().bold()),
            )];
            for (idx, item) in command_items().iter().enumerate() {
                lines.push(node(
                    format!("help-cmd-{idx}"),
                    Text::new(format!("{} — {}", item.usage, item.summary)),
                ));
            }
            lines.push(node(
                "help-keys",
                Text::new(
                    "Keys: Ctrl+P palette · Ctrl+R reasoning · Ctrl+D diff · Ctrl+C cancel/exit",
                ),
            ));
            let mut dialog = Dialog::new(lines);
            dialog.state.is_open = true;
            Some(node("overlay-help", dialog))
        }
        ActiveOverlay::Diff {
            title,
            old_text,
            new_text,
            split,
        } => {
            let mode = if *split {
                DiffMode::Split
            } else {
                DiffMode::Unified
            };
            let diff = DiffView::between(old_text, new_text)
                .with_title(title.clone())
                .with_mode(mode);
            let mut dialog = Dialog::new(vec![node("overlay-diff-view", diff)]);
            dialog.state.is_open = true;
            Some(node("overlay-diff", dialog))
        }
        ActiveOverlay::Notice { title, message } => {
            let mut dialog = Dialog::with_default_actions()
                .with_title(title.clone())
                .with_message(message.clone());
            dialog.state.is_open = true;
            Some(node("overlay-notice", dialog))
        }
    }
}

/// Builds a transient toast notification node when present.
#[must_use]
pub(super) fn build_toast(state: &ReplState) -> Option<Node> {
    state
        .toast
        .as_deref()
        .map(|msg| node("toast", Toast::new(ToastKind::Info, msg)))
}
