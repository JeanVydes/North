//! Pure `CallId`-correlated tool card builders using `terminalui::components::console::Console`.

use crate::repl::state::{BackgroundJobView, ToolCardState, ToolCardStatus};
use terminalui::components::console::Console;
use terminalui::{Node, Stack, Text, TextStyle, Theme, node};

/// Builds one pure [`Node`] for a `CallId`-correlated tool card.
#[must_use]
pub(super) fn build_tool_node(card: &ToolCardState) -> Node {
    let duration = card
        .duration_ms
        .map_or_else(String::new, |ms| format!(" · {ms}ms"));
    let job = card
        .job_id
        .as_deref()
        .map_or_else(String::new, |id| format!(" · job:{id}"));
    let label = if card.summary.is_empty() {
        format!("{} [{}]{duration}{job}", card.name, card.status.label())
    } else {
        format!(
            "{} {} [{}]{duration}{job}",
            card.name,
            card.summary,
            card.status.label()
        )
    };
    let mut console = Console::new(if card.summary.is_empty() {
        card.name.clone()
    } else {
        card.summary.clone()
    })
    .with_header_label(label)
    .with_max_visible(6)
    .with_expanded(card.expanded)
    .with_output_visible(card.expanded || !card.output.is_empty());

    for line in &card.output {
        console.push_chunk(&line.text, line.is_stderr);
    }
    match card.status {
        ToolCardStatus::Started | ToolCardStatus::Running => {}
        ToolCardStatus::Completed => console.set_exit(Some(0)),
        ToolCardStatus::Failed => console.set_exit(Some(1)),
        ToolCardStatus::Cancelled
        | ToolCardStatus::DisclosureDenied
        | ToolCardStatus::NotExecuted => console.set_exit(None),
    }
    node(format!("tool-{}", card.call_id), console)
}

/// Builds a compact list of background shell jobs reported by `north.shell.query`.
#[must_use]
pub(super) fn build_jobs_strip(jobs: &[BackgroundJobView], theme: &Theme) -> Option<Node> {
    if jobs.is_empty() {
        return None;
    }
    let mut rows = Vec::with_capacity(jobs.len());
    for job in jobs.iter().take(4) {
        let mode = if job.is_pty { "pty" } else { "pipe" };
        let line = format!("bg {} [{mode}/{}] {}", job.job_id, job.status, job.command);
        rows.push(node(
            format!("bg-job-{}", job.job_id),
            Text::new(line).with_style(TextStyle::default().fg(theme.muted)),
        ));
    }
    Some(node("bg-jobs", Stack::vertical().children(rows)))
}
