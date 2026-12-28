//! Top-level pure layout builder and headless `ratatui::buffer::Buffer` renderer.

use super::{composer, footer, message, overlays, reasoning, tool};
use crate::repl::config::{ThemeName, resolve_theme};
use crate::repl::state::{MessageVisibility, ReplState};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use terminalui::components::separator::Separator;
use terminalui::{Node, Stack, Text, TextStyle, Tree, node};

/// Builds a pure `terminalui::Tree` representing the current [`ReplState`].
#[must_use]
pub fn build_tree(state: &ReplState, area: Rect) -> Tree {
    let theme = resolve_theme(&state.config.ui, &state.config.ui.theme)
        .unwrap_or_else(|_| ThemeName::Dark.palette());
    let header_text = match (
        state.conversation.session_id.as_deref(),
        state.conversation.conversation_id.as_deref(),
    ) {
        (Some(sid), Some(cid)) => format!("North REPL · session:{sid} · conv:{cid}"),
        (Some(sid), None) => format!("North REPL · session:{sid}"),
        _ => "North REPL".to_owned(),
    };
    let header = node(
        "header",
        Text::new(header_text).with_style(TextStyle::default().bold().fg(theme.primary)),
    );

    let mut transcript_nodes = Vec::new();
    for entry in &state.transcript {
        if entry.visibility == MessageVisibility::UserVisible {
            transcript_nodes.push(message::build_message_node(entry, &theme));
        }
    }
    for card in state.tools.values() {
        transcript_nodes.push(tool::build_tool_node(card));
    }
    if let Some(exec) = &state.execution {
        for block in &exec.reasoning {
            transcript_nodes.push(reasoning::build_reasoning_node(
                &format!("live-r-{}", block.index),
                block,
            ));
        }
        if !exec.text.is_empty() {
            transcript_nodes.push(node("live-stream-text", Text::new(exec.text.clone())));
        }
    }
    if let Some(jobs) = tool::build_jobs_strip(&state.shell_jobs, &theme) {
        transcript_nodes.push(jobs);
    }
    if transcript_nodes.is_empty() {
        transcript_nodes.push(node(
            "empty-transcript",
            Text::new("Ready. Type a prompt or /help for commands.")
                .with_style(TextStyle::default().fg(theme.muted)),
        ));
    }

    // Clamp transcript rows gracefully so tiny terminals never underflow.
    let budget_rows = usize::from(area.height.saturating_sub(6)).max(1);
    let skip = transcript_nodes
        .len()
        .saturating_sub(budget_rows.saturating_add(state.scroll_from_bottom));
    let visible: Vec<Node> = transcript_nodes.into_iter().skip(skip).collect();

    let root_children = vec![
        header,
        node("transcript", Stack::vertical().children(visible)),
        node("sep-composer", Separator::new()),
        composer::build_composer(state, &theme),
        footer::build_footer(state),
    ];
    Tree::new(node("root", Stack::vertical().children(root_children)))
}

/// Renders [`ReplState`] purely into `buf` inside `area` (zero I/O, zero panics).
pub fn render_state(state: &ReplState, area: Rect, buf: &mut Buffer) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let theme = resolve_theme(&state.config.ui, &state.config.ui.theme)
        .unwrap_or_else(|_| ThemeName::Dark.palette());
    let mut tree = build_tree(state, area);
    tree.render(area, buf, &theme);
    if let Some(toast) = overlays::build_toast(state) {
        let mut toast_tree = Tree::new(toast);
        toast_tree.render(area, buf, &theme);
    }
    if let Some(overlay) = overlays::build_overlay(state) {
        let mut overlay_tree = Tree::new(overlay);
        overlay_tree.render(area, buf, &theme);
    }
}
