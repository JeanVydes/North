//! Default ergonomic keymap entries for [`super::KeybindRegistry`].

use super::{KeyBinding, KeyChord, KeyCommand as Cmd, KeyContext as Ctx};
use crossterm::event::{KeyCode as Kc, KeyModifiers as Km};

type BindingRow = (Ctx, Kc, Km, Cmd, &'static str, Option<&'static str>);

#[rustfmt::skip]
pub(super) fn default_bindings() -> Vec<KeyBinding> {
    let (c, a, s, n) = (Km::CONTROL, Km::ALT, Km::SHIFT, Km::NONE);
    let rows: &[BindingRow] = &[
        // Global
        (Ctx::Global, Kc::Char('q'), c, Cmd::Quit, "Quit REPL immediately", Some("^Q quit")),
        (Ctx::Global, Kc::Char('c'), c, Cmd::SmartCancel, "Cancel run / clear / 2x quit", None),
        (Ctx::Global, Kc::Char('p'), c, Cmd::TogglePalette, "Open command palette", Some("^P cmds")),
        (Ctx::Global, Kc::Char('t'), c, Cmd::ToggleLatestThinking, "Toggle latest thinking block", Some("^T think")),
        (Ctx::Global, Kc::Char('r'), c, Cmd::ToggleLatestThinking, "Toggle latest thinking (alias)", None),
        (Ctx::Global, Kc::Char('t'), a, Cmd::ToggleAllThinking, "Expand/collapse all thinking", None),
        (Ctx::Global, Kc::Char('o'), c, Cmd::ToggleLatestTool, "Toggle latest tool card", Some("^O tool")),
        (Ctx::Global, Kc::Char('m'), a, Cmd::CycleDeliveryMode, "Cycle delivery (steer/queue/interrupt)", None),
        (Ctx::Global, Kc::Char('d'), c, Cmd::ToggleDiff, "Toggle latest edit diff", None),
        (Ctx::Global, Kc::Char('l'), c, Cmd::ClearTranscript, "Clear transcript viewport", None),
        (Ctx::Global, Kc::F(1), n, Cmd::ToggleHelp, "Show help and keybindings", None),
        // Autocomplete popup
        (Ctx::Autocomplete, Kc::Tab, n, Cmd::AutocompleteAccept, "Complete slash command", None),
        (Ctx::Autocomplete, Kc::Enter, n, Cmd::AutocompleteAccept, "Select slash command", None),
        (Ctx::Autocomplete, Kc::Up, n, Cmd::AutocompletePrev, "Previous suggestion", None),
        (Ctx::Autocomplete, Kc::Down, n, Cmd::AutocompleteNext, "Next suggestion", None),
        (Ctx::Autocomplete, Kc::Esc, n, Cmd::AutocompleteClose, "Close suggestions", None),
        // Composer
        (Ctx::Composer, Kc::Enter, s, Cmd::InsertNewline, "Insert newline", None),
        (Ctx::Composer, Kc::Enter, a, Cmd::InsertNewline, "Insert newline (alt)", None),
        (Ctx::Composer, Kc::Char('j'), c, Cmd::InsertNewline, "Insert newline (Ctrl+J)", None),
        (Ctx::Composer, Kc::Enter, n, Cmd::Submit, "Send prompt or command", None),
        (Ctx::Composer, Kc::Up, n, Cmd::HistoryPrev, "Previous prompt / scroll", None),
        (Ctx::Composer, Kc::Down, n, Cmd::HistoryNext, "Next prompt / scroll", None),
        (Ctx::Composer, Kc::PageUp, n, Cmd::ScrollPageUp, "Scroll transcript up", None),
        (Ctx::Composer, Kc::PageDown, n, Cmd::ScrollPageDown, "Scroll transcript down", None),
        (Ctx::Composer, Kc::End, c, Cmd::ScrollBottom, "Jump to latest message", None),
        (Ctx::Composer, Kc::Esc, n, Cmd::SmartCancel, "Cancel active run or clear", None),
        // Overlays
        (Ctx::OverlayPalette, Kc::Esc, n, Cmd::DismissOverlay, "Close palette", None),
        (Ctx::OverlayPalette, Kc::Up, n, Cmd::AutocompletePrev, "Previous command", None),
        (Ctx::OverlayPalette, Kc::Down, n, Cmd::AutocompleteNext, "Next command", None),
        (Ctx::OverlayPalette, Kc::Enter, n, Cmd::Submit, "Run selected command", None),
        (Ctx::OverlayDiff, Kc::Esc, n, Cmd::DismissOverlay, "Close diff viewer", None),
        (Ctx::OverlayDiff, Kc::Char('q'), n, Cmd::DismissOverlay, "Close diff viewer", None),
        (Ctx::OverlayDiff, Kc::Char('s'), n, Cmd::ToggleDiffSplit, "Toggle split/unified diff", None),
        (Ctx::OverlayModal, Kc::Esc, n, Cmd::DismissOverlay, "Close dialog", None),
        (Ctx::OverlayModal, Kc::Enter, n, Cmd::DismissOverlay, "Close dialog", None),
        (Ctx::OverlayModal, Kc::Char('q'), n, Cmd::DismissOverlay, "Close dialog", None),
    ];
    rows.iter()
        .copied()
        .map(|(context, code, modifiers, command, description, footer_hint)| KeyBinding {
            context,
            chord: KeyChord::new(code, modifiers),
            command,
            description,
            footer_hint,
        })
        .collect()
}
