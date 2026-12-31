//! Keyboard and mouse event translation powered by [`KeybindRegistry`].

mod helpers;
mod mouse;

pub use helpers::{filtered_palette, refresh_suggestions, toggle_latest_diff};
pub use mouse::handle_mouse;

use crate::repl::keybinds::{KeyCommand, KeyContext, KeybindRegistry};
use crate::repl::state::{ActiveOverlay, ReplState};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use helpers::{accept_palette, accept_suggestion, history_step, smart_cancel, toggle_palette};

/// High-level action produced by one keyboard event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplAction {
    /// No action needed.
    None,
    /// Re-render the screen.
    Redraw,
    /// Submit the current composer buffer (slash command or prompt).
    Submit(String),
    /// Cancel active execution (or clear composer / double-press quit).
    CancelOrExit,
    /// Open a new session tab.
    NewTab,
    /// Switch focus to an open session tab.
    SwitchTab(usize),
    /// Close an open session tab.
    CloseTab(usize),
    /// Exit immediately (`Alt+Q` / `Ctrl+Q` / `/exit`).
    Exit,
}

/// Applies one terminal key event using the default [`KeybindRegistry`].
pub fn handle_key(state: &mut ReplState, key: KeyEvent) -> ReplAction {
    handle_key_with(state, key, &KeybindRegistry::default_registry())
}

/// Applies one terminal key event using `registry`.
pub fn handle_key_with(
    state: &mut ReplState,
    key: KeyEvent,
    registry: &KeybindRegistry,
) -> ReplAction {
    if key.kind == KeyEventKind::Release {
        return ReplAction::None;
    }
    let context = active_context(state);
    if let Some(cmd) = registry.resolve(context, key) {
        return dispatch_command(state, cmd, context, key);
    }
    match context {
        KeyContext::OverlayPalette => handle_palette_text(state, key),
        KeyContext::Composer | KeyContext::Autocomplete => handle_composer_text(state, key),
        _ => ReplAction::None,
    }
}

fn active_context(state: &ReplState) -> KeyContext {
    match state.overlay {
        ActiveOverlay::Palette { .. } => KeyContext::OverlayPalette,
        ActiveOverlay::Diff { .. } => KeyContext::OverlayDiff,
        ActiveOverlay::Help | ActiveOverlay::Notice { .. } => KeyContext::OverlayModal,
        ActiveOverlay::None => {
            if !state.suggestions.is_empty() && state.composer.trim_start().starts_with('/') {
                KeyContext::Autocomplete
            } else {
                KeyContext::Composer
            }
        }
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "exhaustive semantic KeyCommand handler"
)]
fn dispatch_command(
    state: &mut ReplState,
    cmd: KeyCommand,
    context: KeyContext,
    key: KeyEvent,
) -> ReplAction {
    match cmd {
        KeyCommand::Quit => ReplAction::Exit,
        KeyCommand::SmartCancel => smart_cancel(state),
        KeyCommand::TogglePalette => {
            toggle_palette(state);
            ReplAction::Redraw
        }
        KeyCommand::ToggleLatestThinking => {
            if !state.toggle_latest_reasoning() {
                state.set_toast("no thinking blocks in this session");
            }
            ReplAction::Redraw
        }
        KeyCommand::ToggleAllThinking => {
            let expanded = state.toggle_all_reasoning();
            state.set_toast(if expanded {
                "thinking: auto-expand ON"
            } else {
                "thinking: auto-expand OFF"
            });
            ReplAction::Redraw
        }
        KeyCommand::ToggleLatestTool => {
            let expanded = state.toggle_all_tools();
            state.set_toast(if expanded {
                "tools: expanded (new tools auto-expand)"
            } else {
                "tools: collapsed"
            });
            ReplAction::Redraw
        }
        KeyCommand::ToggleDiff => {
            toggle_latest_diff(state);
            ReplAction::Redraw
        }
        KeyCommand::ToggleHelp => {
            state.overlay = if matches!(state.overlay, ActiveOverlay::Help) {
                ActiveOverlay::None
            } else {
                ActiveOverlay::Help
            };
            ReplAction::Redraw
        }
        KeyCommand::CycleDeliveryMode => {
            let next = state.config.session.delivery.cycle();
            state.config.session.delivery = next;
            state.set_toast(format!("delivery mode: {}", next.as_str()));
            ReplAction::Redraw
        }
        KeyCommand::ClearTranscript => {
            state.transcript.clear();
            state.scroll_from_bottom = 0;
            state.set_toast("viewport cleared (host history preserved)");
            ReplAction::Redraw
        }
        KeyCommand::DismissOverlay => {
            state.overlay = ActiveOverlay::None;
            ReplAction::Redraw
        }
        KeyCommand::FocusComposer => {
            state.overlay = ActiveOverlay::None;
            if !state.composer.trim_start().starts_with('/') {
                state.suggestions.clear();
                state.selected_suggestion = 0;
            }
            ReplAction::Redraw
        }
        KeyCommand::ToggleDiffSplit => {
            if let ActiveOverlay::Diff { split, .. } = &mut state.overlay {
                *split = !*split;
            }
            ReplAction::Redraw
        }
        KeyCommand::AutocompleteClose => {
            state.suggestions.clear();
            state.selected_suggestion = 0;
            ReplAction::Redraw
        }
        KeyCommand::AutocompletePrev => {
            if context == KeyContext::OverlayPalette {
                if let ActiveOverlay::Palette { query, selected } = &mut state.overlay {
                    let count = filtered_palette(query).len();
                    if count > 0 {
                        *selected = if *selected == 0 {
                            count.saturating_sub(1)
                        } else {
                            selected.saturating_sub(1)
                        };
                    }
                }
            } else {
                let count = state.suggestions.len();
                if count > 0 {
                    state.selected_suggestion = if state.selected_suggestion == 0 {
                        count.saturating_sub(1)
                    } else {
                        state.selected_suggestion.saturating_sub(1)
                    };
                }
            }
            ReplAction::Redraw
        }
        KeyCommand::AutocompleteNext => {
            if context == KeyContext::OverlayPalette {
                if let ActiveOverlay::Palette { query, selected } = &mut state.overlay {
                    let count = filtered_palette(query).len();
                    if count > 0 {
                        let next = selected.saturating_add(1);
                        *selected = if next >= count { 0 } else { next };
                    }
                }
            } else {
                let count = state.suggestions.len();
                if count > 0 {
                    let next = state.selected_suggestion.saturating_add(1);
                    state.selected_suggestion = if next >= count { 0 } else { next };
                }
            }
            ReplAction::Redraw
        }
        KeyCommand::AutocompleteAccept => accept_suggestion(state, key.code == KeyCode::Enter),
        KeyCommand::InsertNewline => {
            state.composer.push('\n');
            ReplAction::Redraw
        }
        KeyCommand::Submit => {
            if context == KeyContext::OverlayPalette {
                return accept_palette(state);
            }
            let text = std::mem::take(&mut state.composer);
            state.suggestions.clear();
            state.selected_suggestion = 0;
            state.history_cursor = None;
            state.scroll_from_bottom = 0;
            if text.trim().is_empty() {
                ReplAction::Redraw
            } else {
                ReplAction::Submit(text)
            }
        }
        KeyCommand::HistoryPrev => history_step(state, true),
        KeyCommand::HistoryNext => history_step(state, false),
        KeyCommand::ScrollPageUp => {
            state.scroll_from_bottom = state.scroll_from_bottom.saturating_add(8);
            ReplAction::Redraw
        }
        KeyCommand::ScrollPageDown => {
            state.scroll_from_bottom = state.scroll_from_bottom.saturating_sub(8);
            ReplAction::Redraw
        }
        KeyCommand::ScrollBottom => {
            state.scroll_from_bottom = 0;
            ReplAction::Redraw
        }
        KeyCommand::NewTab => ReplAction::NewTab,
        KeyCommand::PrevTab => {
            let count = state.tabs.len();
            if count > 1 {
                let target = if state.active_tab == 0 {
                    count.saturating_sub(1)
                } else {
                    state.active_tab.saturating_sub(1)
                };
                return ReplAction::SwitchTab(target);
            }
            ReplAction::None
        }
        KeyCommand::NextTab => {
            let count = state.tabs.len();
            if count > 1 {
                let next = state.active_tab.saturating_add(1);
                let target = if next >= count { 0 } else { next };
                return ReplAction::SwitchTab(target);
            }
            ReplAction::None
        }
        KeyCommand::CloseTab => ReplAction::CloseTab(state.active_tab),
        KeyCommand::JumpTab(idx) => ReplAction::SwitchTab(usize::from(idx)),
    }
}

fn handle_palette_text(state: &mut ReplState, key: KeyEvent) -> ReplAction {
    if let ActiveOverlay::Palette { query, selected } = &mut state.overlay {
        match key.code {
            KeyCode::Backspace => {
                let _ = query.pop();
                *selected = 0;
            }
            KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                query.push(ch);
                *selected = 0;
            }
            _ => return ReplAction::None,
        }
    }
    ReplAction::Redraw
}

fn handle_composer_text(state: &mut ReplState, key: KeyEvent) -> ReplAction {
    match key.code {
        KeyCode::Backspace => {
            let _ = state.composer.pop();
            refresh_suggestions(state);
            ReplAction::Redraw
        }
        KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            state.composer.push(ch);
            refresh_suggestions(state);
            ReplAction::Redraw
        }
        _ => ReplAction::None,
    }
}
