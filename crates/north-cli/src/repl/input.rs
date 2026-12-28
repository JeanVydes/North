//! Keyboard event translation into high-level REPL actions.

use crate::repl::command::{CommandCatalogItem, command_items, suggest_arguments};
use crate::repl::precedence::resolve_selection;
use crate::repl::state::{ActiveOverlay, ReplState};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// High-level action produced by one keyboard event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplAction {
    /// No action needed.
    None,
    /// Re-render the screen.
    Redraw,
    /// Submit the current composer buffer (slash command or prompt).
    Submit(String),
    /// Cancel active execution (or exit when idle).
    CancelOrExit,
    /// Exit immediately.
    Exit,
}

/// Applies one terminal key event to [`ReplState`] and returns any follow-up action.
pub fn handle_key(state: &mut ReplState, key: KeyEvent) -> ReplAction {
    if key.kind == KeyEventKind::Release {
        return ReplAction::None;
    }
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if ctrl {
        return match key.code {
            KeyCode::Char('c') => ReplAction::CancelOrExit,
            KeyCode::Char('p') => {
                toggle_palette(state);
                ReplAction::Redraw
            }
            KeyCode::Char('r') => {
                let _ = state.toggle_latest_reasoning();
                ReplAction::Redraw
            }
            KeyCode::Char('d') => {
                toggle_latest_diff(state);
                ReplAction::Redraw
            }
            _ => ReplAction::None,
        };
    }

    if !matches!(state.overlay, ActiveOverlay::None) {
        return handle_overlay_key(state, key);
    }

    match key.code {
        KeyCode::Enter => {
            let text = std::mem::take(&mut state.composer);
            state.suggestions.clear();
            state.selected_suggestion = 0;
            if text.trim().is_empty() {
                ReplAction::Redraw
            } else {
                ReplAction::Submit(text)
            }
        }
        KeyCode::Tab => {
            accept_suggestion(state);
            ReplAction::Redraw
        }
        KeyCode::Up => {
            if state.suggestions.is_empty() {
                state.scroll_from_bottom = state.scroll_from_bottom.saturating_add(1);
            } else {
                state.selected_suggestion = state.selected_suggestion.saturating_sub(1);
            }
            ReplAction::Redraw
        }
        KeyCode::Down => {
            if state.suggestions.is_empty() {
                state.scroll_from_bottom = state.scroll_from_bottom.saturating_sub(1);
            } else {
                let max = state.suggestions.len().saturating_sub(1);
                state.selected_suggestion = state.selected_suggestion.saturating_add(1).min(max);
            }
            ReplAction::Redraw
        }
        KeyCode::PageUp => {
            state.scroll_from_bottom = state.scroll_from_bottom.saturating_add(8);
            ReplAction::Redraw
        }
        KeyCode::PageDown => {
            state.scroll_from_bottom = state.scroll_from_bottom.saturating_sub(8);
            ReplAction::Redraw
        }
        KeyCode::Backspace => {
            let _ = state.composer.pop();
            refresh_suggestions(state);
            ReplAction::Redraw
        }
        KeyCode::Esc => {
            state.composer.clear();
            state.suggestions.clear();
            state.selected_suggestion = 0;
            ReplAction::Redraw
        }
        KeyCode::Char(ch) => {
            state.composer.push(ch);
            refresh_suggestions(state);
            ReplAction::Redraw
        }
        _ => ReplAction::None,
    }
}

fn handle_overlay_key(state: &mut ReplState, key: KeyEvent) -> ReplAction {
    match &mut state.overlay {
        ActiveOverlay::Palette { selected, .. } => {
            let count = command_items().len();
            match key.code {
                KeyCode::Esc => state.overlay = ActiveOverlay::None,
                KeyCode::Up => *selected = selected.saturating_sub(1),
                KeyCode::Down => {
                    *selected = selected.saturating_add(1).min(count.saturating_sub(1));
                }
                KeyCode::Enter => {
                    let chosen: Option<&CommandCatalogItem> = command_items().get(*selected);
                    state.overlay = ActiveOverlay::None;
                    if let Some(item) = chosen {
                        if matches!(
                            item.name,
                            "/compact" | "/clear" | "/help" | "/exit" | "/diff"
                        ) {
                            return ReplAction::Submit(item.name.to_owned());
                        }
                        state.composer = format!("{} ", item.name);
                        refresh_suggestions(state);
                    }
                }
                _ => {}
            }
            ReplAction::Redraw
        }
        ActiveOverlay::Diff { split, .. } => {
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => state.overlay = ActiveOverlay::None,
                KeyCode::Char('s') => *split = !*split,
                _ => {}
            }
            ReplAction::Redraw
        }
        ActiveOverlay::Help | ActiveOverlay::Notice { .. } => {
            if matches!(key.code, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q')) {
                state.overlay = ActiveOverlay::None;
            }
            ReplAction::Redraw
        }
        ActiveOverlay::None => ReplAction::None,
    }
}

fn toggle_palette(state: &mut ReplState) {
    if matches!(state.overlay, ActiveOverlay::Palette { .. }) {
        state.overlay = ActiveOverlay::None;
    } else {
        state.overlay = ActiveOverlay::Palette {
            query: String::new(),
            selected: 0,
        };
    }
}

/// Opens the latest tool edit diff overlay, or closes it when already open.
pub fn toggle_latest_diff(state: &mut ReplState) {
    if matches!(state.overlay, ActiveOverlay::Diff { .. }) {
        state.overlay = ActiveOverlay::None;
        return;
    }
    let found =
        state
            .tools
            .values()
            .rev()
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
        state.toast = Some("no edit diffs available in this session".to_owned());
    }
}

fn accept_suggestion(state: &mut ReplState) {
    if let Some(suggestion) = state.suggestions.get(state.selected_suggestion) {
        state.composer.clone_from(&suggestion.value);
        state.suggestions.clear();
        state.selected_suggestion = 0;
    }
}

/// Recomputes live slash-command suggestions for the current composer text.
pub fn refresh_suggestions(state: &mut ReplState) {
    let active_binding = state
        .catalog
        .as_ref()
        .and_then(|cat| resolve_selection(&state.layers, cat).ok())
        .map(|eff| eff.binding);
    state.suggestions = suggest_arguments(
        &state.composer,
        state.catalog.as_ref(),
        active_binding.as_ref(),
        &state.config.ui,
        &state.known_sessions,
    );
    state.selected_suggestion = 0;
}
