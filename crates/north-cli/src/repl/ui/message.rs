//! Pure message node builders for visible transcript entries.

use crate::repl::state::{TranscriptEntry, TranscriptRole};
use terminalui::{Node, Stack, Text, TextStyle, Theme, node};

/// Builds one pure [`Node`] for a finalized visible transcript entry.
#[must_use]
pub(super) fn build_message_node(entry: &TranscriptEntry, theme: &Theme) -> Node {
    let (label, color) = match entry.role {
        TranscriptRole::User => ("you", theme.primary),
        TranscriptRole::Assistant => ("north", theme.accent),
        TranscriptRole::Extension => ("extension", theme.success),
        TranscriptRole::System => ("system", theme.warning),
    };
    let mut children = vec![node(
        format!("msg-hdr-{}", entry.id),
        Text::new(label).with_style(TextStyle::default().bold().fg(color)),
    )];
    for block in &entry.reasoning {
        children.push(super::reasoning::build_reasoning_node(
            &format!("msg-{}-r-{}", entry.id, block.index),
            block,
        ));
    }
    for (idx, line) in entry.text.lines().enumerate() {
        children.push(node(
            format!("msg-line-{}-{idx}", entry.id),
            Text::new(line.to_owned()),
        ));
    }
    if entry.text.is_empty() {
        children.push(node(format!("msg-empty-{}", entry.id), Text::new("")));
    }
    node(
        format!("msg-{}", entry.id),
        Stack::vertical().children(children),
    )
}
