//! List, tab, and policy-filtered agent cycling helpers split from `input/dispatch.rs`.

use super::ReplAction;
use super::helpers::{filtered_conversations, filtered_palette};
use crate::repl::keybinds::KeyContext;
use crate::repl::precedence::resolve_selection;
use crate::repl::state::{ActiveOverlay, ReplState};

pub(super) fn step_list(state: &mut ReplState, context: KeyContext, prev: bool) -> ReplAction {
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

pub(super) fn step_tab(state: &ReplState, prev: bool) -> ReplAction {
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

pub(super) fn cycle_agent(state: &mut ReplState) -> ReplAction {
    let Some(cat) = state.catalog.as_ref() else {
        state.set_toast("no agent catalog loaded");
        return ReplAction::Redraw;
    };
    let allowed: Vec<_> = cat
        .agents
        .iter()
        .filter(|a| cat.session_policy.allows(&a.id))
        .collect();
    if allowed.is_empty() {
        state.set_toast("no agents available");
        return ReplAction::Redraw;
    }
    let current = resolve_selection(&state.layers, cat)
        .ok()
        .map(|eff| eff.agent)
        .or_else(|| state.layers.agent_override.clone());
    let next_idx = current
        .as_deref()
        .and_then(|id| allowed.iter().position(|a| a.id == id))
        .map_or(0, |idx| {
            let next = idx.saturating_add(1);
            if next >= allowed.len() { 0 } else { next }
        });
    if let Some(agent) = allowed.get(next_idx) {
        let (id, name) = (agent.id.clone(), agent.name.clone());
        state.layers.agent_override = Some(id.clone());
        if let Some(limit) = resolve_selection(&state.layers, cat)
            .ok()
            .and_then(|e| e.binding.max_context)
        {
            state.budget.seed_limit(limit);
        }
        state.set_toast(format!("agent: {id} ({name})"));
    }
    ReplAction::Redraw
}
