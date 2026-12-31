//! Helper routines for palette/session filtering, `@file` mentions, history, diff, and cancel.

use crate::repl::command::{
    CommandCatalogItem, active_at_mention, command_items, suggest_arguments_with_conversations,
    suggest_workspace_files,
};
use crate::repl::precedence::resolve_selection;
use crate::repl::state::{ActiveOverlay, ConversationSummary, ReplState};
use std::time::{Duration, Instant};

use super::ReplAction;

const DOUBLE_CTRL_C_WINDOW: Duration = Duration::from_millis(1500);

pub(super) fn smart_cancel(state: &mut ReplState) -> ReplAction {
    if state.execution.is_some() {
        state.last_ctrl_c = None;
        return ReplAction::CancelOrExit;
    }
    if !matches!(state.overlay, ActiveOverlay::None) {
        state.overlay = ActiveOverlay::None;
        return ReplAction::Redraw;
    }
    if !state.composer.is_empty() {
        state.composer_clear();
        state.suggestions.clear();
        state.selected_suggestion = 0;
        state.history_cursor = None;
        state.last_ctrl_c = None;
        return ReplAction::Redraw;
    }
    let now = Instant::now();
    if let Some(prev) = state.last_ctrl_c
        && now.saturating_duration_since(prev) <= DOUBLE_CTRL_C_WINDOW
    {
        return ReplAction::Exit;
    }
    state.last_ctrl_c = Some(now);
    state.set_toast("Press Ctrl+C again or Alt+Q to quit");
    ReplAction::Redraw
}

pub(super) fn history_step(state: &mut ReplState, prev: bool) -> ReplAction {
    if state.input_history.is_empty() {
        if prev {
            state.scroll_from_bottom = state.scroll_from_bottom.saturating_add(1);
        } else {
            state.scroll_from_bottom = state.scroll_from_bottom.saturating_sub(1);
        }
        return ReplAction::Redraw;
    }
    let len = state.input_history.len();
    let next_idx = if prev {
        Some(match state.history_cursor {
            None => len.saturating_sub(1),
            Some(i) => i.saturating_sub(1),
        })
    } else {
        match state.history_cursor {
            Some(i) if i.saturating_add(1) < len => Some(i.saturating_add(1)),
            _ => None,
        }
    };
    state.history_cursor = next_idx;
    if let Some(idx) = next_idx
        && let Some(item) = state.input_history.get(idx).cloned()
    {
        state.composer_set(item);
    } else {
        state.composer_clear();
    }
    refresh_suggestions(state);
    ReplAction::Redraw
}

/// Filtered command catalog items matching a palette query substring.
#[must_use]
pub fn filtered_palette(query: &str) -> Vec<&'static CommandCatalogItem> {
    let needle = query.trim().to_ascii_lowercase();
    command_items()
        .iter()
        .filter(|item| {
            needle.is_empty()
                || item.name.to_ascii_lowercase().contains(&needle)
                || item.summary.to_ascii_lowercase().contains(&needle)
        })
        .collect()
}

/// Filtered persisted conversations matching a session-switcher query substring.
#[must_use]
pub fn filtered_conversations<'a>(
    conversations: &'a [ConversationSummary],
    query: &str,
) -> Vec<&'a ConversationSummary> {
    let needle = query.trim().to_ascii_lowercase();
    conversations
        .iter()
        .filter(|conv| {
            needle.is_empty()
                || conv.id.to_ascii_lowercase().contains(&needle)
                || conv.name.to_ascii_lowercase().contains(&needle)
        })
        .collect()
}

pub(super) fn accept_palette(state: &mut ReplState) -> ReplAction {
    let chosen = match &state.overlay {
        ActiveOverlay::Palette { query, selected } => {
            filtered_palette(query).get(*selected).copied()
        }
        _ => None,
    };
    state.overlay = ActiveOverlay::None;
    if let Some(item) = chosen {
        return select_command_item(state, item.name, true);
    }
    ReplAction::Redraw
}

pub(super) fn accept_sessions(state: &mut ReplState) -> ReplAction {
    let chosen = match &state.overlay {
        ActiveOverlay::Sessions { query, selected } => {
            filtered_conversations(&state.known_conversations, query)
                .get(*selected)
                .map(|c| c.id.clone())
        }
        _ => None,
    };
    state.overlay = ActiveOverlay::None;
    match chosen {
        Some(id) => ReplAction::OpenConversation(id),
        None => ReplAction::Redraw,
    }
}

pub(super) fn accept_suggestion(state: &mut ReplState, submit_no_arg: bool) -> ReplAction {
    let chosen = state
        .suggestions
        .get(state.selected_suggestion)
        .map(|s| s.value.clone());
    let Some(value) = chosen else {
        return ReplAction::Redraw;
    };
    if value.starts_with('@')
        && let Some((start, _)) = active_at_mention(&state.composer, state.composer_cursor)
    {
        let end = state.composer_cursor.min(state.composer.len());
        let inserted = format!("{value} ");
        state.composer.replace_range(start..end, &inserted);
        state.composer_cursor = start.saturating_add(inserted.len());
        state.suggestions.clear();
        state.selected_suggestion = 0;
        return ReplAction::Redraw;
    }
    select_command_item(state, &value, submit_no_arg)
}

fn select_command_item(state: &mut ReplState, value: &str, submit_no_arg: bool) -> ReplAction {
    let no_arg = matches!(
        value,
        "/compact" | "/clear" | "/help" | "/exit" | "/diff" | "/sessions" | "/copy"
    );
    let needs_arg = matches!(
        value,
        "/agent" | "/model" | "/effort" | "/delivery" | "/theme" | "/session" | "/attach"
    );
    if no_arg && submit_no_arg {
        state.composer_clear();
        state.suggestions.clear();
        state.selected_suggestion = 0;
        return ReplAction::Submit(value.to_owned());
    }
    if needs_arg && !value.contains(' ') {
        state.composer_set(format!("{value} "));
        refresh_suggestions(state);
        return ReplAction::Redraw;
    }
    state.composer_set(value.to_owned());
    state.suggestions.clear();
    state.selected_suggestion = 0;
    if submit_no_arg && value.contains(' ') {
        state.composer_clear();
        return ReplAction::Submit(value.to_owned());
    }
    ReplAction::Redraw
}

pub(super) fn toggle_palette(state: &mut ReplState) {
    state.overlay = if matches!(state.overlay, ActiveOverlay::Palette { .. }) {
        ActiveOverlay::None
    } else {
        ActiveOverlay::Palette {
            query: String::new(),
            selected: 0,
        }
    };
}

pub(super) fn toggle_sessions(state: &mut ReplState) {
    state.overlay = if matches!(state.overlay, ActiveOverlay::Sessions { .. }) {
        ActiveOverlay::None
    } else {
        ActiveOverlay::Sessions {
            query: String::new(),
            selected: 0,
        }
    };
}

/// Opens the latest tool edit diff overlay, or closes it when already open.
pub fn toggle_latest_diff(state: &mut ReplState) {
    if matches!(state.overlay, ActiveOverlay::Diff { .. }) {
        state.overlay = ActiveOverlay::None;
        return;
    }
    let found = state
        .tool_order
        .iter()
        .rev()
        .filter_map(|id| state.tools.get(id))
        .chain(state.tools.values().rev())
        .find_map(|card| match (&card.old_text, &card.new_text) {
            (Some(old_text), Some(new_text)) => Some((
                if card.summary.is_empty() {
                    card.name.clone()
                } else {
                    card.summary.clone()
                },
                old_text.clone(),
                new_text.clone(),
            )),
            _ => None,
        });
    if let Some((title, old_text, new_text)) = found {
        state.overlay = ActiveOverlay::Diff {
            title,
            old_text,
            new_text,
            split: false,
        };
    } else {
        state.set_toast("no edit diffs available in this session");
    }
}

/// Recomputes live `/` slash-command or `@file` mention suggestions for the composer.
pub fn refresh_suggestions(state: &mut ReplState) {
    state.clamp_composer_cursor();
    if state.composer.trim_start().starts_with('/') {
        let active_binding = state
            .catalog
            .as_ref()
            .and_then(|cat| resolve_selection(&state.layers, cat).ok())
            .map(|eff| eff.binding);
        let open_ids: Vec<String> = state
            .tabs
            .iter()
            .map(|t| t.conversation_id.clone())
            .collect();
        state.suggestions = suggest_arguments_with_conversations(
            &state.composer,
            state.catalog.as_ref(),
            active_binding.as_ref(),
            &state.config.ui,
            &state.known_conversations,
            &open_ids,
        );
        state.selected_suggestion = 0;
        return;
    }
    if let Some((_, query)) = active_at_mention(&state.composer, state.composer_cursor)
        && let Ok(cwd) = std::env::current_dir()
    {
        state.suggestions = suggest_workspace_files(query, &cwd);
        state.selected_suggestion = 0;
        return;
    }
    state.suggestions.clear();
    state.selected_suggestion = 0;
}
