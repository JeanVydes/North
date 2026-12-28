//! Pure collapsible reasoning block builder (collapsed by default).

use crate::repl::state::ReasoningBlock;
use terminalui::components::expandable::Expandable;
use terminalui::{Node, node};

/// Builds an [`Expandable`] reasoning summary node (collapsed unless toggled).
#[must_use]
pub(super) fn build_reasoning_node(id: &str, block: &ReasoningBlock) -> Node {
    let arrow = if block.expanded { "▾" } else { "▸" };
    let title = format!("{arrow} reasoning summary ({} chars)", block.text.len());
    let lines: Vec<String> = if block.text.is_empty() {
        vec!["(empty)".to_owned()]
    } else {
        block.text.lines().map(ToOwned::to_owned).collect()
    };
    let view = Expandable::with_lines(title, lines).with_expanded(block.expanded);
    node(id.to_owned(), view)
}
