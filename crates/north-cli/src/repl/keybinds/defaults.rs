//! Default ergonomic keymap entries for [`super::KeybindRegistry`].

use super::{KeyBinding, KeyChord, KeyCommand as Cmd, KeyContext as Ctx};
use crossterm::event::{KeyCode as Kc, KeyModifiers as Km};

type BindingRow = (Ctx, Kc, Km, Cmd, &'static str, Option<&'static str>);

#[allow(clippy::too_many_lines, reason = "declarative keybind table")]
#[rustfmt::skip]
pub(super) fn default_bindings() -> Vec<KeyBinding> {
    let (c, a, s, n) = (Km::CONTROL, Km::ALT, Km::SHIFT, Km::NONE);
    let rows: &[BindingRow] = &[
        // Global (Zellij-safe primary chords; Ctrl+P/T/O/Q retained as aliases)
        (Ctx::Global, Kc::Char('q'), a, Cmd::Quit, "Quit REPL immediately", Some("Alt+Q quit")),
        (Ctx::Global, Kc::Char('q'), c, Cmd::Quit, "Quit REPL (alias)", None),
        (Ctx::Global, Kc::Char('c'), c, Cmd::SmartCancel, "Cancel run / clear / 2x quit", None),
        (Ctx::Global, Kc::Char('k'), c, Cmd::TogglePalette, "Open command palette", Some("^K cmds")),
        (Ctx::Global, Kc::F(2), n, Cmd::TogglePalette, "Open command palette (F2)", None),
        (Ctx::Global, Kc::Char('p'), c, Cmd::TogglePalette, "Open command palette (alias)", None),
        (Ctx::Global, Kc::Char('r'), c, Cmd::ToggleLatestThinking, "Toggle latest thinking block", Some("^R think")),
        (Ctx::Global, Kc::F(3), n, Cmd::ToggleLatestThinking, "Toggle latest thinking (F3)", None),
        (Ctx::Global, Kc::Char('r'), a, Cmd::ToggleLatestThinking, "Toggle latest thinking (alias)", None),
        (Ctx::Global, Kc::Char('t'), c, Cmd::ToggleLatestThinking, "Toggle latest thinking (alias)", None),
        (Ctx::Global, Kc::F(4), n, Cmd::ToggleAllThinking, "Expand/collapse all thinking", None),
        (Ctx::Global, Kc::Char('t'), a, Cmd::ToggleAllThinking, "Expand/collapse all thinking (alias)", None),
        (Ctx::Global, Kc::Char('e'), c, Cmd::ToggleLatestTool, "Toggle latest tool card", Some("^E tool")),
        (Ctx::Global, Kc::F(5), n, Cmd::ToggleLatestTool, "Toggle latest tool card (F5)", None),
        (Ctx::Global, Kc::Char('e'), a, Cmd::ToggleLatestTool, "Toggle latest tool card (alias)", None),
        (Ctx::Global, Kc::Char('o'), c, Cmd::ToggleLatestTool, "Toggle latest tool card (alias)", None),
        (Ctx::Global, Kc::Char('d'), c, Cmd::ToggleDiff, "Toggle latest edit diff", Some("^D diff")),
        (Ctx::Global, Kc::F(6), n, Cmd::ToggleDiff, "Toggle latest edit diff (F6)", None),
        (Ctx::Global, Kc::Char('d'), a, Cmd::ToggleDiff, "Toggle latest edit diff (alias)", None),
        (Ctx::Global, Kc::Char('m'), a, Cmd::CycleDeliveryMode, "Cycle delivery (steer/queue/interrupt)", None),
        (Ctx::Global, Kc::F(7), n, Cmd::CycleDeliveryMode, "Cycle delivery mode (F7)", None),
        (Ctx::Global, Kc::Char('b'), a, Cmd::ToggleRail, "Toggle inspector side rail", Some("Alt+B rail")),
        (Ctx::Global, Kc::F(11), n, Cmd::ToggleRail, "Toggle inspector side rail (F11)", None),
        (Ctx::Global, Kc::Char('s'), a, Cmd::ToggleSessions, "Open session switcher", Some("Alt+S sess")),
        (Ctx::Global, Kc::F(12), n, Cmd::ToggleSessions, "Open session switcher (F12)", None),
        (Ctx::Global, Kc::Char('y'), a, Cmd::CopyLastResponse, "Copy latest assistant response", None),
        (Ctx::Global, Kc::BackTab, s, Cmd::CycleAgent, "Cycle active agent", None),
        (Ctx::Global, Kc::BackTab, n, Cmd::CycleAgent, "Cycle active agent", None),
        (Ctx::Global, Kc::Char('l'), c, Cmd::ClearTranscript, "Clear transcript viewport", None),
        (Ctx::Global, Kc::F(1), n, Cmd::ToggleHelp, "Show help and keybindings", None),
        (Ctx::Global, Kc::F(8), n, Cmd::NewTab, "Open new session tab", None),
        (Ctx::Global, Kc::F(9), n, Cmd::PrevTab, "Previous session tab", None),
        (Ctx::Global, Kc::F(10), n, Cmd::NextTab, "Next session tab", None),
        (Ctx::Global, Kc::Char('w'), a, Cmd::CloseTab, "Close current session tab", None),
        (Ctx::Global, Kc::Char('1'), a, Cmd::JumpTab(0), "Switch to tab 1", None),
        (Ctx::Global, Kc::Char('2'), a, Cmd::JumpTab(1), "Switch to tab 2", None),
        (Ctx::Global, Kc::Char('3'), a, Cmd::JumpTab(2), "Switch to tab 3", None),
        (Ctx::Global, Kc::Char('4'), a, Cmd::JumpTab(3), "Switch to tab 4", None),
        (Ctx::Global, Kc::Char('5'), a, Cmd::JumpTab(4), "Switch to tab 5", None),
        (Ctx::Global, Kc::Char('6'), a, Cmd::JumpTab(5), "Switch to tab 6", None),
        (Ctx::Global, Kc::Char('7'), a, Cmd::JumpTab(6), "Switch to tab 7", None),
        (Ctx::Global, Kc::Char('8'), a, Cmd::JumpTab(7), "Switch to tab 8", None),
        (Ctx::Global, Kc::Char('9'), a, Cmd::JumpTab(8), "Switch to tab 9", None),
        // Autocomplete popup
        (Ctx::Autocomplete, Kc::Tab, n, Cmd::AutocompleteAccept, "Complete slash command", None),
        (Ctx::Autocomplete, Kc::Enter, n, Cmd::AutocompleteAccept, "Select slash command", None),
        (Ctx::Autocomplete, Kc::Up, n, Cmd::AutocompletePrev, "Previous suggestion", None),
        (Ctx::Autocomplete, Kc::Down, n, Cmd::AutocompleteNext, "Next suggestion", None),
        (Ctx::Autocomplete, Kc::Esc, n, Cmd::AutocompleteClose, "Close suggestions", None),
        // Composer
        (Ctx::Composer, Kc::Tab, n, Cmd::FocusComposer, "Focus prompt composer", None),
        (Ctx::Composer, Kc::Enter, s, Cmd::InsertNewline, "Insert newline", None),
        (Ctx::Composer, Kc::Enter, a, Cmd::InsertNewline, "Insert newline (alt)", None),
        (Ctx::Composer, Kc::Char('j'), c, Cmd::InsertNewline, "Insert newline (Ctrl+J)", None),
        (Ctx::Composer, Kc::Enter, n, Cmd::Submit, "Send prompt or command", None),
        (Ctx::Composer, Kc::Up, n, Cmd::HistoryPrev, "Previous prompt / scroll", None),
        (Ctx::Composer, Kc::Down, n, Cmd::HistoryNext, "Next prompt / scroll", None),
        (Ctx::Composer, Kc::PageUp, n, Cmd::ScrollPageUp, "Scroll transcript up", None),
        (Ctx::Composer, Kc::PageDown, n, Cmd::ScrollPageDown, "Scroll transcript down", None),
        (Ctx::Composer, Kc::End, c, Cmd::ScrollBottom, "Jump to latest message", None),
        (Ctx::Composer, Kc::Left, n, Cmd::CursorLeft, "Move cursor left", None),
        (Ctx::Composer, Kc::Right, n, Cmd::CursorRight, "Move cursor right", None),
        (Ctx::Composer, Kc::Left, s, Cmd::SelectLeft, "Extend selection left", None),
        (Ctx::Composer, Kc::Right, s, Cmd::SelectRight, "Extend selection right", None),
        (Ctx::Composer, Kc::Char('a'), c, Cmd::SelectAll, "Select entire draft", None),
        (Ctx::Composer, Kc::Char('z'), c, Cmd::Undo, "Undo composer edit", None),
        (Ctx::Composer, Kc::Char('y'), c, Cmd::Redo, "Redo composer edit", None),
        (Ctx::Composer, Kc::Char('z'), a, Cmd::Redo, "Redo composer edit (alt)", None),
        (Ctx::Composer, Kc::Char('v'), c, Cmd::PasteClipboard, "Paste text or image from clipboard", None),
        (Ctx::Composer, Kc::Home, n, Cmd::CursorHome, "Move cursor to line start", None),
        (Ctx::Composer, Kc::End, n, Cmd::CursorEnd, "Move cursor to line end", None),
        (Ctx::Composer, Kc::Delete, n, Cmd::DeleteForward, "Delete character forward", None),
        (Ctx::Composer, Kc::Char('w'), c, Cmd::DeletePrevWord, "Delete previous word", None),
        (Ctx::Composer, Kc::Char('u'), c, Cmd::ClearComposer, "Clear composer line", None),
        (Ctx::Composer, Kc::Esc, n, Cmd::SmartCancel, "Cancel active run or clear", None),
        // Overlays (Esc or Tab always restores composer focus)
        (Ctx::OverlayPalette, Kc::Esc, n, Cmd::DismissOverlay, "Close palette", None),
        (Ctx::OverlayPalette, Kc::Tab, n, Cmd::DismissOverlay, "Close palette & focus composer", None),
        (Ctx::OverlayPalette, Kc::Up, n, Cmd::AutocompletePrev, "Previous command", None),
        (Ctx::OverlayPalette, Kc::Down, n, Cmd::AutocompleteNext, "Next command", None),
        (Ctx::OverlayPalette, Kc::Enter, n, Cmd::Submit, "Run selected command", None),
        (Ctx::OverlaySessions, Kc::Esc, n, Cmd::DismissOverlay, "Close session switcher", None),
        (Ctx::OverlaySessions, Kc::Tab, n, Cmd::DismissOverlay, "Close switcher & focus composer", None),
        (Ctx::OverlaySessions, Kc::Up, n, Cmd::AutocompletePrev, "Previous conversation", None),
        (Ctx::OverlaySessions, Kc::Down, n, Cmd::AutocompleteNext, "Next conversation", None),
        (Ctx::OverlaySessions, Kc::Enter, n, Cmd::Submit, "Open selected conversation", None),
        (Ctx::OverlayDiff, Kc::Esc, n, Cmd::DismissOverlay, "Close diff viewer", None),
        (Ctx::OverlayDiff, Kc::Tab, n, Cmd::DismissOverlay, "Close diff & focus composer", None),
        (Ctx::OverlayDiff, Kc::Char('q'), n, Cmd::DismissOverlay, "Close diff viewer", None),
        (Ctx::OverlayDiff, Kc::Char('s'), n, Cmd::ToggleDiffSplit, "Toggle split/unified diff", None),
        (Ctx::OverlayModal, Kc::Esc, n, Cmd::DismissOverlay, "Close dialog", None),
        (Ctx::OverlayModal, Kc::Tab, n, Cmd::DismissOverlay, "Close dialog & focus composer", None),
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
