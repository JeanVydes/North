//! Structured, extensible keybind registry shared by input dispatch, `/help`, and footer hints.

mod defaults;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::fmt;

/// A keyboard chord (normalized key code + modifier bitmask).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyChord {
    /// Crossterm key code.
    pub code: KeyCode,
    /// Crossterm modifiers mask.
    pub modifiers: KeyModifiers,
}

impl KeyChord {
    /// Builds a new [`KeyChord`].
    #[must_use]
    pub const fn new(code: KeyCode, modifiers: KeyModifiers) -> Self {
        Self { code, modifiers }
    }

    /// Returns `true` if `event` matches this chord (case-insensitive for ASCII letters with Ctrl/Alt).
    #[must_use]
    pub fn matches(self, event: KeyEvent) -> bool {
        let relevant = KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT;
        let ev_mods = event.modifiers & relevant;
        let self_mods = self.modifiers & relevant;
        let ctrl_or_alt =
            self_mods.contains(KeyModifiers::CONTROL) || self_mods.contains(KeyModifiers::ALT);
        if ctrl_or_alt {
            // Terminals often drop SHIFT or vary casing for Ctrl/Alt + letter.
            let same_base_mods = (ev_mods & (KeyModifiers::CONTROL | KeyModifiers::ALT))
                == (self_mods & (KeyModifiers::CONTROL | KeyModifiers::ALT));
            if let (KeyCode::Char(a), KeyCode::Char(b)) = (self.code, event.code) {
                return same_base_mods && a.eq_ignore_ascii_case(&b);
            }
        }
        ev_mods == self_mods && self.code == event.code
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.modifiers.contains(KeyModifiers::CONTROL) {
            f.write_str("Ctrl+")?;
        }
        if self.modifiers.contains(KeyModifiers::ALT) {
            f.write_str("Alt+")?;
        }
        if self.modifiers.contains(KeyModifiers::SHIFT) {
            f.write_str("Shift+")?;
        }
        match self.code {
            KeyCode::Char(' ') => f.write_str("Space"),
            KeyCode::Char(ch) => write!(f, "{}", ch.to_ascii_uppercase()),
            KeyCode::Enter => f.write_str("Enter"),
            KeyCode::Tab => f.write_str("Tab"),
            KeyCode::Esc => f.write_str("Esc"),
            KeyCode::Up => f.write_str("↑"),
            KeyCode::Down => f.write_str("↓"),
            KeyCode::PageUp => f.write_str("PgUp"),
            KeyCode::PageDown => f.write_str("PgDn"),
            KeyCode::End => f.write_str("End"),
            KeyCode::Home => f.write_str("Home"),
            KeyCode::Left => f.write_str("←"),
            KeyCode::Right => f.write_str("→"),
            KeyCode::BackTab => f.write_str("Shift+Tab"),
            KeyCode::Delete => f.write_str("Del"),
            KeyCode::F(n) => write!(f, "F{n}"),
            other => write!(f, "{other:?}"),
        }
    }
}

/// Active interaction scope for context-sensitive keybind resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyContext {
    /// Always active regardless of focus or overlay.
    Global,
    /// Slash command palette overlay.
    OverlayPalette,
    /// Interactive persisted-session switcher overlay.
    OverlaySessions,
    /// File edit diff viewer overlay.
    OverlayDiff,
    /// Help or notice modal overlay.
    OverlayModal,
    /// Slash-command autocomplete popup open above composer.
    Autocomplete,
    /// Main prompt composer input.
    Composer,
}

/// Semantic REPL commands triggered by keybindings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyCommand {
    /// Exit immediately.
    Quit,
    /// Cancel active execution, clear composer, or double-press to quit.
    SmartCancel,
    /// Toggle slash command palette overlay.
    TogglePalette,
    /// Toggle expand/collapse on latest reasoning/thinking block.
    ToggleLatestThinking,
    /// Expand or collapse all reasoning/thinking blocks.
    ToggleAllThinking,
    /// Toggle expand/collapse on latest tool card.
    ToggleLatestTool,
    /// Toggle file edit diff overlay.
    ToggleDiff,
    /// Toggle keybind & command help overlay.
    ToggleHelp,
    /// Cycle streaming delivery policy (`steer` -> `queue` -> `interrupt`).
    CycleDeliveryMode,
    /// Clear the local transcript viewport.
    ClearTranscript,
    /// Submit composer text (or selected suggestion).
    Submit,
    /// Insert a literal newline in the composer.
    InsertNewline,
    /// Highlight next autocomplete suggestion.
    AutocompleteNext,
    /// Highlight previous autocomplete suggestion.
    AutocompletePrev,
    /// Accept highlighted autocomplete suggestion into composer.
    AutocompleteAccept,
    /// Close autocomplete popup without clearing composer.
    AutocompleteClose,
    /// Recall older prompt history entry (or scroll up if empty).
    HistoryPrev,
    /// Recall newer prompt history entry (or scroll down if empty).
    HistoryNext,
    /// Scroll transcript up by one page.
    ScrollPageUp,
    /// Scroll transcript down by one page.
    ScrollPageDown,
    /// Jump transcript scroll back to bottom.
    ScrollBottom,
    /// Toggle unified/split mode inside diff overlay.
    ToggleDiffSplit,
    /// Dismiss active overlay modal.
    DismissOverlay,
    /// Return focus cleanly to the prompt composer (dismissing suggestions/overlays).
    FocusComposer,
    /// Open a new conversation tab.
    NewTab,
    /// Focus the previous conversation tab.
    PrevTab,
    /// Focus the next conversation tab.
    NextTab,
    /// Close the currently focused conversation tab.
    CloseTab,
    /// Toggle collapsible side inspector rail (`Alt+B` / `F11`).
    ToggleRail,
    /// Toggle interactive session switcher modal (`Alt+S` / `F12`).
    ToggleSessions,
    /// Cycle effective agent (`Shift+Tab`).
    CycleAgent,
    /// Copy latest assistant response to clipboard via OSC 52 (`Alt+Y`).
    CopyLastResponse,
    /// Move composer cursor one character left.
    CursorLeft,
    /// Move composer cursor one character right.
    CursorRight,
    /// Move composer cursor to start of line.
    CursorHome,
    /// Move composer cursor to end of line.
    CursorEnd,
    /// Delete character at/after composer cursor.
    DeleteForward,
    /// Delete previous word before composer cursor (`Ctrl+W`).
    DeletePrevWord,
    /// Clear the entire composer draft (`Ctrl+U`).
    ClearComposer,
    /// Undo previous composer edit (`Ctrl+Z`).
    Undo,
    /// Redo undone composer edit (`Ctrl+Y` / `Alt+Z`).
    Redo,
    /// Extend composer selection one character/chip left (`Shift+Left`).
    SelectLeft,
    /// Extend composer selection one character/chip right (`Shift+Right`).
    SelectRight,
    /// Select entire composer draft (`Ctrl+A`).
    SelectAll,
    /// Read from system clipboard (`Ctrl+V`).
    PasteClipboard,
    /// Jump directly to tab index `0..=8` (`Alt+1`..`Alt+9`).
    JumpTab(u8),
}

/// One registered binding entry powering dispatch, `/help`, and footer hints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyBinding {
    /// Scope in which this binding applies.
    pub context: KeyContext,
    /// Trigger chord.
    pub chord: KeyChord,
    /// Semantic command executed on match.
    pub command: KeyCommand,
    /// Human-readable description shown in `/help`.
    pub description: &'static str,
    /// Optional ultra-compact footer hint (e.g. `"^Q quit"`).
    pub footer_hint: Option<&'static str>,
}

/// Ordered keybind registry supporting context fallback to [`KeyContext::Global`].
#[derive(Clone, Debug)]
pub struct KeybindRegistry {
    bindings: Vec<KeyBinding>,
}

impl Default for KeybindRegistry {
    fn default() -> Self {
        Self::default_registry()
    }
}

impl KeybindRegistry {
    /// Constructs the default ergonomic North REPL keymap.
    #[must_use]
    pub fn default_registry() -> Self {
        Self {
            bindings: defaults::default_bindings(),
        }
    }

    /// Resolves `event` in `context`, falling back to [`KeyContext::Global`].
    #[must_use]
    pub fn resolve(&self, context: KeyContext, event: KeyEvent) -> Option<KeyCommand> {
        if let Some(found) = self
            .bindings
            .iter()
            .find(|b| b.context == context && b.chord.matches(event))
        {
            return Some(found.command);
        }
        if context != KeyContext::Global {
            return self
                .bindings
                .iter()
                .find(|b| b.context == KeyContext::Global && b.chord.matches(event))
                .map(|b| b.command);
        }
        None
    }

    /// All bindings suitable for display in `/help`.
    #[must_use]
    pub fn help_entries(&self) -> &[KeyBinding] {
        &self.bindings
    }

    /// Compact hints displayed in the footer bar.
    #[must_use]
    pub fn footer_hints(&self) -> Vec<&'static str> {
        self.bindings.iter().filter_map(|b| b.footer_hint).collect()
    }
}
