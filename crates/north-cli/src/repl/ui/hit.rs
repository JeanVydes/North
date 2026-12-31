//! Mouse hit-test map and composer cursor coordinates recorded during rendering.

use ratatui::layout::Rect;

/// Semantic target activated by clicking a rendered row or badge span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClickTarget {
    /// Toggle a reasoning block inside a finalized transcript entry.
    ToggleEntryReasoning {
        /// Index inside `ReplState::transcript`.
        entry_idx: usize,
        /// Index inside `TranscriptEntry::reasoning`.
        block_idx: usize,
    },
    /// Toggle a reasoning block inside the live streaming execution.
    ToggleLiveReasoning {
        /// Native part index (`ReasoningBlock::index`).
        block_idx: u32,
    },
    /// Toggle expand/collapse on a tool call card.
    ToggleTool(String),
    /// Open the full diff viewer overlay for a tool call card.
    OpenToolDiff(String),
    /// Accept a slash-command suggestion row.
    SelectSuggestion(usize),
    /// Accept a command palette row.
    SelectPaletteItem(usize),
    /// Switch focus to an open session tab.
    FocusTab(usize),
    /// Close an open session tab.
    CloseTab(usize),
    /// Open a brand-new session tab.
    NewTab,
    /// Open or focus a persisted conversation ID in a tab.
    OpenConversation(String),
    /// Cycle effective agent (`Shift+Tab`).
    CycleAgent,
    /// Cycle streaming delivery policy (`Alt+M`).
    CycleDeliveryMode,
    /// Jump transcript viewport back to the latest message.
    ScrollBottom,
}

/// One clickable horizontal span on a single terminal row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowHit {
    /// Terminal row coordinate (0-indexed).
    pub row: u16,
    /// Inclusive starting column.
    pub x_start: u16,
    /// Exclusive ending column.
    pub x_end: u16,
    /// Action triggered on left click inside `[x_start, x_end)`.
    pub target: ClickTarget,
}

/// Complete hit-test table produced by one render pass.
#[derive(Clone, Debug, Default)]
pub struct UiHitMap {
    /// Bounds of the prompt composer box.
    pub composer_rect: Rect,
    /// Bounds of the scrollable transcript viewport.
    pub transcript_rect: Rect,
    /// Bounds of the footer `mode:<policy>` indicator.
    pub footer_mode_rect: Option<Rect>,
    /// Bounds of the active centered overlay modal, if any.
    pub overlay_rect: Option<Rect>,
    /// Bounds of the floating slash-command autocomplete popup, if visible.
    pub autocomplete_rect: Option<Rect>,
    /// Clickable rows/badges painted in front-last order.
    pub rows: Vec<RowHit>,
    /// Exact terminal cursor position inside the composer (when no overlay is open).
    pub cursor_pos: Option<(u16, u16)>,
}

impl UiHitMap {
    /// Returns the topmost clickable target at `(col, row)`, if any.
    #[must_use]
    pub fn hit_row(&self, col: u16, row: u16) -> Option<&ClickTarget> {
        self.rows
            .iter()
            .rev()
            .find(|hit| hit.row == row && col >= hit.x_start && col < hit.x_end)
            .map(|hit| &hit.target)
    }

    /// Returns `true` when `(col, row)` falls inside `rect`.
    #[must_use]
    pub const fn contains(rect: Rect, col: u16, row: u16) -> bool {
        col >= rect.x
            && col < rect.x.saturating_add(rect.width)
            && row >= rect.y
            && row < rect.y.saturating_add(rect.height)
    }
}
