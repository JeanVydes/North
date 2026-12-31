//! Keyboard and mouse event translation powered by [`KeybindRegistry`].

mod dispatch;
mod helpers;
mod mouse;
mod nav;

pub use helpers::{
    filtered_conversations, filtered_palette, refresh_suggestions, toggle_latest_diff,
};
pub use mouse::handle_mouse;

use crate::repl::keybinds::{KeyContext, KeybindRegistry};
use crate::repl::state::{ActiveOverlay, ReplState};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use dispatch::dispatch_command;

/// High-level action produced by one keyboard, mouse, or paste event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplAction {
    /// No action needed.
    None,
    /// Re-render the screen.
    Redraw,
    /// Submit the current composer buffer (slash command or prompt).
    Submit(String),
    /// Submit the full inline [`ComposerDraft`](crate::repl::state::ComposerDraft) preserving
    /// exact order of text and attachment chips.
    SubmitDraft,
    /// Read and paste text or image bytes from the system clipboard.
    PasteClipboard,
    /// Cancel active execution (or clear composer / double-press quit).
    CancelOrExit,
    /// Open a new session tab.
    NewTab,
    /// Switch focus to an open session tab.
    SwitchTab(usize),
    /// Close an open session tab.
    CloseTab(usize),
    /// Open or focus a persisted conversation ID in a tab.
    OpenConversation(String),
    /// Copy text to the terminal clipboard via OSC 52.
    CopyText(String),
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
        KeyContext::OverlayPalette | KeyContext::OverlaySessions => {
            handle_overlay_query_text(state, key)
        }
        KeyContext::Composer | KeyContext::Autocomplete => handle_composer_text(state, key),
        _ => ReplAction::None,
    }
}

/// Handles a bracketed paste event cleanly without prematurely submitting newlines.
///
/// Absolute dropped file paths / `file://` URIs pointing to supported media/documents are
/// staged as inline attachment chips; pasted text longer than 64 characters becomes a visual chip.
pub fn handle_paste(state: &mut ReplState, text: &str) -> ReplAction {
    if text.is_empty() {
        return ReplAction::None;
    }
    match &mut state.overlay {
        ActiveOverlay::None => {
            if !try_stage_dropped_file(state, text) {
                let _ = state.composer_paste_text(text);
            }
            refresh_suggestions(state);
            ReplAction::Redraw
        }
        ActiveOverlay::Palette { query, selected }
        | ActiveOverlay::Sessions { query, selected } => {
            let clean: String = text.chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
            query.push_str(&clean);
            *selected = 0;
            ReplAction::Redraw
        }
        ActiveOverlay::Help | ActiveOverlay::Diff { .. } | ActiveOverlay::Notice { .. } => {
            ReplAction::None
        }
    }
}

fn try_stage_dropped_file(state: &mut ReplState, raw: &str) -> bool {
    use crate::repl::precedence::resolve_selection;
    use crate::repl::state::{detect_mime_with_path, stage_attachment};
    use std::io::Read;
    use std::path::Path;

    let trimmed = raw.trim();
    if trimmed.contains('\n') || trimmed.contains('\r') {
        return false;
    }
    let unquoted = trimmed
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .or_else(|| trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')))
        .unwrap_or(trimmed);
    let candidate = unquoted.strip_prefix("file://").unwrap_or(unquoted);
    if !candidate.starts_with('/') {
        return false;
    }
    let path = Path::new(candidate);
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    let mut sample = [0u8; 4096];
    let Ok(n) = std::fs::File::open(path).and_then(|mut f| f.read(&mut sample)) else {
        return false;
    };
    let slice = sample.get(..n).unwrap_or(&[]);
    if detect_mime_with_path(path, slice).is_none() {
        return false;
    }
    let active_binding = state
        .catalog
        .as_ref()
        .and_then(|c| resolve_selection(&state.layers, c).ok())
        .map(|eff| eff.binding);
    match stage_attachment(
        path,
        slice,
        meta.len(),
        state.draft.attachments().len(),
        active_binding.as_ref(),
    ) {
        Ok(item) => {
            let msg = format!(
                "attached {} ({}, {} B)",
                item.display_name(),
                item.mime,
                item.bytes
            );
            state.composer_insert_attachment(item);
            state.set_toast(msg);
        }
        Err(err) => state.set_toast(err.to_string()),
    }
    true
}

fn active_context(state: &ReplState) -> KeyContext {
    match state.overlay {
        ActiveOverlay::Palette { .. } => KeyContext::OverlayPalette,
        ActiveOverlay::Sessions { .. } => KeyContext::OverlaySessions,
        ActiveOverlay::Diff { .. } => KeyContext::OverlayDiff,
        ActiveOverlay::Help | ActiveOverlay::Notice { .. } => KeyContext::OverlayModal,
        ActiveOverlay::None => {
            if state.suggestions.is_empty() {
                KeyContext::Composer
            } else {
                KeyContext::Autocomplete
            }
        }
    }
}

fn handle_overlay_query_text(state: &mut ReplState, key: KeyEvent) -> ReplAction {
    match &mut state.overlay {
        ActiveOverlay::Palette { query, selected }
        | ActiveOverlay::Sessions { query, selected } => match key.code {
            KeyCode::Backspace => {
                let _ = query.pop();
                *selected = 0;
            }
            KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                query.push(ch);
                *selected = 0;
            }
            _ => return ReplAction::None,
        },
        _ => return ReplAction::None,
    }
    ReplAction::Redraw
}

fn handle_composer_text(state: &mut ReplState, key: KeyEvent) -> ReplAction {
    match key.code {
        KeyCode::Backspace => {
            let _ = state.composer_backspace();
            refresh_suggestions(state);
            ReplAction::Redraw
        }
        KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            state.composer_insert_char(ch);
            refresh_suggestions(state);
            ReplAction::Redraw
        }
        _ => ReplAction::None,
    }
}
