//! Pure status footer displaying session policy, agent/model/effort, and context budget gauge.

use crate::repl::precedence::resolve_selection;
use crate::repl::state::{ReplState, SessionStatus};
use terminalui::components::gauge::Gauge;
use terminalui::components::statusbar::StatusBar;
use terminalui::{Node, Stack, Text, node};

/// Builds the compact footer with status bar and context-budget gauge.
#[must_use]
pub(super) fn build_footer(state: &ReplState) -> Node {
    let status = match &state.conversation.status {
        SessionStatus::Disconnected => "disconnected",
        SessionStatus::Connecting => "connecting",
        SessionStatus::Connected => "connected",
        SessionStatus::Denied(_) => "denied",
        SessionStatus::Error(_) => "error",
    };
    let selection = state
        .catalog
        .as_ref()
        .map(|cat| resolve_selection(&state.layers, cat));
    let left_label = match selection {
        Some(Ok(eff)) => {
            let effort = eff.reasoning.as_ref().map_or_else(
                || "auto".to_owned(),
                crate::repl::precedence::EffortSpec::display,
            );
            format!(
                "{status} · agent:{} · {}/{} · effort:{effort}",
                eff.agent, eff.binding.provider, eff.binding.model
            )
        }
        Some(Err(_)) => format!("{status} · selection incomplete"),
        None => format!("{status} · theme:{}", state.config.ui.theme),
    };

    let budget_label = match state.budget.limit_tokens {
        Some(limit) => format!(
            "ctx {}/{} ({})",
            state.budget.used_tokens,
            limit,
            state.budget.confidence.label()
        ),
        None if state.budget.used_tokens > 0 => format!(
            "ctx {} ({})",
            state.budget.used_tokens,
            state.budget.confidence.label()
        ),
        None => "ctx n/a".to_owned(),
    };
    let bar = StatusBar::new()
        .left(vec![node("footer-left", Text::new(left_label))])
        .right(vec![node("footer-right", Text::new(budget_label))]);
    let gauge = Gauge::new(state.budget.ratio());
    node(
        "footer",
        Stack::vertical().children(vec![node("footer-bar", bar), node("footer-gauge", gauge)]),
    )
}
