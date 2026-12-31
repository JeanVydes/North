//! Semantic `KeyCommand` dispatch extracted from `repl/input.rs`.

use super::ReplAction;
use super::helpers::{
    accept_palette, accept_sessions, accept_suggestion, filtered_conversations, filtered_palette,
    history_step, smart_cancel, toggle_latest_diff, toggle_palette, toggle_sessions,
};
use crate::repl::keybinds::{KeyCommand, KeyContext};
use crate::repl::precedence::resolve_selection;
use crate::repl::state::{ActiveOverlay, ReplState};
use crossterm::event::{KeyCode, KeyEvent};

#[allow(
    clippy::too_many_lines,
    reason = "exhaustive semantic KeyCommand handler"
)]
pub(super) fn dispatch_command(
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
        KeyCommand::ToggleSessions => {
            toggle_sessions(state);
            ReplAction::Redraw
        }
        KeyCommand::ToggleRail => {
            state.show_rail = !state.show_rail;
            state.set_toast(if state.show_rail {
                "inspector rail: shown"
            } else {
                "inspector rail: hidden"
            });
            ReplAction::Redraw
        }
        KeyCommand::CycleAgent => cycle_agent(state),
        KeyCommand::CopyLastResponse => {
            if let Some(text) = state.latest_assistant_text() {
                let owned = text.to_owned();
                state.set_toast("copied latest response to clipboard");
                ReplAction::CopyText(owned)
            } else {
                state.set_toast("no assistant response to copy");
                ReplAction::Redraw
            }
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
            super::helpers::refresh_suggestions(state);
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
        KeyCommand::AutocompletePrev => step_list(state, context, true),
        KeyCommand::AutocompleteNext => step_list(state, context, false),
        KeyCommand::AutocompleteAccept => accept_suggestion(state, key.code == KeyCode::Enter),
        KeyCommand::InsertNewline => {
            state.composer_insert_char('\n');
            super::helpers::refresh_suggestions(state);
            ReplAction::Redraw
        }
        KeyCommand::CursorLeft => {
            let _ = state.composer_move_left();
            super::helpers::refresh_suggestions(state);
            ReplAction::Redraw
        }
        KeyCommand::CursorRight => {
            let _ = state.composer_move_right();
            super::helpers::refresh_suggestions(state);
            ReplAction::Redraw
        }
        KeyCommand::CursorHome => {
            state.composer_move_home();
            super::helpers::refresh_suggestions(state);
            ReplAction::Redraw
        }
        KeyCommand::CursorEnd => {
            state.composer_move_end();
            super::helpers::refresh_suggestions(state);
            ReplAction::Redraw
        }
        KeyCommand::DeleteForward => {
            let _ = state.composer_delete_forward();
            super::helpers::refresh_suggestions(state);
            ReplAction::Redraw
        }
        KeyCommand::DeletePrevWord => {
            let _ = state.composer_delete_prev_word();
            super::helpers::refresh_suggestions(state);
            ReplAction::Redraw
        }
        KeyCommand::ClearComposer => {
            state.composer_clear();
            state.suggestions.clear();
            state.selected_suggestion = 0;
            state.history_cursor = None;
            ReplAction::Redraw
        }
        KeyCommand::Submit => {
            if context == KeyContext::OverlayPalette {
                return accept_palette(state);
            }
            if context == KeyContext::OverlaySessions {
                return accept_sessions(state);
            }
            let text = state.composer_take();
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
        KeyCommand::PrevTab => step_tab(state, true),
        KeyCommand::NextTab => step_tab(state, false),
        KeyCommand::CloseTab => ReplAction::CloseTab(state.active_tab),
        KeyCommand::JumpTab(idx) => ReplAction::SwitchTab(usize::from(idx)),
    }
}

fn step_list(state: &mut ReplState, context: KeyContext, prev: bool) -> ReplAction {
    let wrap = |sel: usize, count: usize| -> usize {
        if prev {
            if sel == 0 {
                count.saturating_sub(1)
            } else {
                sel.saturating_sub(1)
            }
        } else if sel.saturating_add(1) >= count {
            0
        } else {
            sel.saturating_add(1)
        }
    };
    match context {
        KeyContext::OverlayPalette => {
            if let ActiveOverlay::Palette { query, selected } = &mut state.overlay {
                let count = filtered_palette(query).len();
                if count > 0 {
                    *selected = wrap(*selected, count);
                }
            }
        }
        KeyContext::OverlaySessions => {
            let count = match &state.overlay {
                ActiveOverlay::Sessions { query, .. } => {
                    filtered_conversations(&state.known_conversations, query).len()
                }
                _ => 0,
            };
            if count > 0
                && let ActiveOverlay::Sessions { selected, .. } = &mut state.overlay
            {
                *selected = wrap(*selected, count);
            }
        }
        _ => {
            let count = state.suggestions.len();
            if count > 0 {
                state.selected_suggestion = wrap(state.selected_suggestion, count);
            }
        }
    }
    ReplAction::Redraw
}

fn step_tab(state: &ReplState, prev: bool) -> ReplAction {
    let count = state.tabs.len();
    if count <= 1 {
        return ReplAction::None;
    }
    let target = if prev {
        if state.active_tab == 0 {
            count.saturating_sub(1)
        } else {
            state.active_tab.saturating_sub(1)
        }
    } else {
        let next = state.active_tab.saturating_add(1);
        if next >= count { 0 } else { next }
    };
    ReplAction::SwitchTab(target)
}

fn cycle_agent(state: &mut ReplState) -> ReplAction {
    let Some(cat) = state.catalog.as_ref() else {
        state.set_toast("no agent catalog loaded");
        return ReplAction::Redraw;
    };
    if cat.agents.is_empty() {
        state.set_toast("no agents available");
        return ReplAction::Redraw;
    }
    let current = resolve_selection(&state.layers, cat)
        .ok()
        .map(|eff| eff.agent)
        .or_else(|| state.layers.agent_override.clone());
    let next_idx = current
        .as_deref()
        .and_then(|id| cat.agents.iter().position(|a| a.id == id))
        .map_or(0, |idx| {
            let next = idx.saturating_add(1);
            if next >= cat.agents.len() { 0 } else { next }
        });
    if let Some(agent) = cat.agents.get(next_idx) {
        let id = agent.id.clone();
        let name = agent.name.clone();
        state.layers.agent_override = Some(id.clone());
        state.set_toast(format!("agent: {id} ({name})"));
    }
    ReplAction::Redraw
}
