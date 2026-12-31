//! Mouse click and wheel translation against the latest [`UiHitMap`].

use super::ReplAction;
use super::helpers;
use crate::repl::state::{ActiveOverlay, ReplState};
use crate::repl::ui::{ClickTarget, UiHitMap};
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

/// Translates one terminal mouse event into a [`ReplAction`].
pub fn handle_mouse(state: &mut ReplState, mouse: MouseEvent) -> ReplAction {
    match mouse.kind {
        MouseEventKind::ScrollUp => scroll_list_or_transcript(state, mouse.column, mouse.row, true),
        MouseEventKind::ScrollDown => {
            scroll_list_or_transcript(state, mouse.column, mouse.row, false)
        }
        MouseEventKind::Down(MouseButton::Left) => {
            handle_left_click(state, mouse.column, mouse.row)
        }
        _ => ReplAction::None,
    }
}

fn scroll_list_or_transcript(state: &mut ReplState, col: u16, row: u16, up: bool) -> ReplAction {
    if let ActiveOverlay::Palette { query, selected } = &mut state.overlay {
        let count = helpers::filtered_palette(query).len();
        if count > 0 {
            *selected = step_wrap(*selected, count, up);
        }
        return ReplAction::Redraw;
    }
    if let ActiveOverlay::Sessions { query, selected } = &mut state.overlay {
        let count = helpers::filtered_conversations(&state.known_conversations, query).len();
        if count > 0 {
            *selected = step_wrap(*selected, count, up);
        }
        return ReplAction::Redraw;
    }
    if state
        .hit_map
        .autocomplete_rect
        .is_some_and(|r| UiHitMap::contains(r, col, row))
        && !state.suggestions.is_empty()
    {
        state.selected_suggestion =
            step_wrap(state.selected_suggestion, state.suggestions.len(), up);
        return ReplAction::Redraw;
    }
    if up {
        state.scroll_from_bottom = state.scroll_from_bottom.saturating_add(3);
    } else {
        state.scroll_from_bottom = state.scroll_from_bottom.saturating_sub(3);
    }
    ReplAction::Redraw
}

fn step_wrap(current: usize, count: usize, up: bool) -> usize {
    if up {
        if current == 0 {
            count.saturating_sub(1)
        } else {
            current.saturating_sub(1)
        }
    } else if current.saturating_add(1) >= count {
        0
    } else {
        current.saturating_add(1)
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "exhaustive ClickTarget dispatch for overlays, tabs, rail, tools, and composer"
)]
fn handle_left_click(state: &mut ReplState, col: u16, row: u16) -> ReplAction {
    if !matches!(state.overlay, ActiveOverlay::None) {
        match state.hit_map.hit_row(col, row).cloned() {
            Some(ClickTarget::SelectPaletteItem(idx)) => {
                if let ActiveOverlay::Palette { selected, .. } = &mut state.overlay {
                    *selected = idx;
                    return helpers::accept_palette(state);
                }
            }
            Some(ClickTarget::OpenConversation(id)) => {
                state.overlay = ActiveOverlay::None;
                return ReplAction::OpenConversation(id);
            }
            _ => {}
        }
        let in_composer = UiHitMap::contains(state.hit_map.composer_rect, col, row);
        let in_overlay = state
            .hit_map
            .overlay_rect
            .is_some_and(|r| UiHitMap::contains(r, col, row));
        if in_composer || !in_overlay {
            state.overlay = ActiveOverlay::None;
            return ReplAction::Redraw;
        }
        return ReplAction::None;
    }

    if let Some(target) = state.hit_map.hit_row(col, row).cloned() {
        return match target {
            ClickTarget::SelectSuggestion(idx) => {
                state.selected_suggestion = idx;
                helpers::accept_suggestion(state, true)
            }
            ClickTarget::SelectPaletteItem(_) => ReplAction::None,
            ClickTarget::FocusTab(idx) => ReplAction::SwitchTab(idx),
            ClickTarget::CloseTab(idx) => ReplAction::CloseTab(idx),
            ClickTarget::NewTab => ReplAction::NewTab,
            ClickTarget::OpenConversation(id) => ReplAction::OpenConversation(id),
            ClickTarget::CycleAgent => {
                let back_tab = crossterm::event::KeyEvent::new(
                    crossterm::event::KeyCode::BackTab,
                    crossterm::event::KeyModifiers::SHIFT,
                );
                super::handle_key(state, back_tab)
            }
            ClickTarget::CycleDeliveryMode => {
                let next = state.config.session.delivery.cycle();
                state.config.session.delivery = next;
                state.set_toast(format!("delivery mode: {}", next.as_str()));
                ReplAction::Redraw
            }
            ClickTarget::ScrollBottom => {
                state.scroll_from_bottom = 0;
                ReplAction::Redraw
            }
            ClickTarget::OpenToolDiff(call_id) => {
                if state.open_tool_diff(&call_id) {
                    ReplAction::Redraw
                } else {
                    ReplAction::None
                }
            }
            ClickTarget::ToggleTool(call_id) => {
                if let Some(card) = state.tools.get_mut(&call_id) {
                    card.expanded = !card.expanded;
                    ReplAction::Redraw
                } else {
                    ReplAction::None
                }
            }
            ClickTarget::ToggleEntryReasoning {
                entry_idx,
                block_idx,
            } => {
                if let Some(block) = state
                    .transcript
                    .get_mut(entry_idx)
                    .and_then(|e| e.reasoning.get_mut(block_idx))
                {
                    block.expanded = !block.expanded;
                    ReplAction::Redraw
                } else {
                    ReplAction::None
                }
            }
            ClickTarget::ToggleLiveReasoning { block_idx } => {
                if let Some(block) = state
                    .execution
                    .as_mut()
                    .and_then(|e| e.reasoning.iter_mut().find(|b| b.index == block_idx))
                {
                    block.expanded = !block.expanded;
                    ReplAction::Redraw
                } else {
                    ReplAction::None
                }
            }
        };
    }

    if state
        .hit_map
        .footer_mode_rect
        .is_some_and(|r| UiHitMap::contains(r, col, row))
    {
        let next = state.config.session.delivery.cycle();
        state.config.session.delivery = next;
        state.set_toast(format!("delivery mode: {}", next.as_str()));
        return ReplAction::Redraw;
    }
    if UiHitMap::contains(state.hit_map.composer_rect, col, row) {
        if !state.suggestions.is_empty() && !state.composer.trim_start().starts_with('/') {
            state.suggestions.clear();
            state.selected_suggestion = 0;
        }
        return ReplAction::Redraw;
    }
    ReplAction::None
}
