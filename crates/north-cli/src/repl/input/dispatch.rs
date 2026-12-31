//! Semantic `KeyCommand` dispatch extracted from `repl/input.rs`.

use super::ReplAction;
use super::helpers::{
    accept_palette, accept_sessions, accept_suggestion, history_step, smart_cancel,
    toggle_latest_diff, toggle_palette, toggle_sessions,
};
use super::nav::{cycle_agent, step_list, step_tab};
use crate::repl::keybinds::{KeyCommand, KeyContext};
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
            state.clear_local_viewport();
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
        KeyCommand::Undo => {
            let _ = state.composer_undo();
            super::helpers::refresh_suggestions(state);
            ReplAction::Redraw
        }
        KeyCommand::Redo => {
            let _ = state.composer_redo();
            super::helpers::refresh_suggestions(state);
            ReplAction::Redraw
        }
        KeyCommand::SelectLeft => {
            let _ = state.composer_select_left();
            ReplAction::Redraw
        }
        KeyCommand::SelectRight => {
            let _ = state.composer_select_right();
            ReplAction::Redraw
        }
        KeyCommand::SelectAll => {
            state.composer_select_all();
            ReplAction::Redraw
        }
        KeyCommand::PasteClipboard => ReplAction::PasteClipboard,
        KeyCommand::Submit => {
            if context == KeyContext::OverlayPalette {
                return accept_palette(state);
            }
            if context == KeyContext::OverlaySessions {
                return accept_sessions(state);
            }
            state.suggestions.clear();
            state.selected_suggestion = 0;
            state.history_cursor = None;
            state.scroll_from_bottom = 0;
            if !state.composer_has_submittable_content() {
                state.composer_clear();
                return ReplAction::Redraw;
            }
            if state.draft.attachments().is_empty() && state.attachments.is_empty() {
                let text = state.composer_take();
                ReplAction::Submit(text)
            } else {
                let text = state.draft.expanded_text();
                if text.trim_start().starts_with('/')
                    && matches!(
                        crate::repl::command::parse_slash_command(&text),
                        Ok(Some(_))
                    )
                {
                    let cmd_text = state.composer_take_plain_keeping_attachments();
                    ReplAction::Submit(cmd_text)
                } else {
                    ReplAction::SubmitDraft
                }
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
