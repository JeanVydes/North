//! Headless `ratatui::buffer::Buffer` render tests across sizes, themes,
//! reduced motion, collapsed/expanded reasoning, tool cards, and overlays.

use north_cli::repl::config::ReplConfig;
use north_cli::repl::state::{
    ActiveExecutionState, ActiveOverlay, BackgroundJobView, BudgetConfidenceView,
    MessageVisibility, ReplState, SessionStatus, ToolCardState, ToolCardStatus, TranscriptEntry,
    TranscriptRole,
};
use north_cli::repl::ui::render_state;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

fn buffer_text(buf: &Buffer) -> String {
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            if let Some(cell) = buf.cell((x, y)) {
                out.push_str(cell.symbol());
            }
        }
        out.push('\n');
    }
    out
}

fn populated_state() -> ReplState {
    let mut state = ReplState::new(ReplConfig::default());
    state.conversation.status = SessionStatus::Connected;
    state.conversation.session_id = Some("sess-123".to_owned());
    state.conversation.conversation_id = Some("conv-456".to_owned());
    state.push_entry(TranscriptEntry {
        id: "u1".to_owned(),
        role: TranscriptRole::User,
        visibility: MessageVisibility::UserVisible,
        text: "inspect workspace".to_owned(),
        reasoning: Vec::new(),
        tool_call_ids: Vec::new(),
    });
    state.push_entry(TranscriptEntry {
        id: "internal-hidden".to_owned(),
        role: TranscriptRole::Extension,
        visibility: MessageVisibility::Internal,
        text: "HIDDEN_SENTINEL".to_owned(),
        reasoning: Vec::new(),
        tool_call_ids: Vec::new(),
    });
    let mut exec = ActiveExecutionState::new("exec-9".to_owned());
    exec.push_reasoning_delta(0, "REASONING_BODY_TEXT");
    exec.push_text_delta("streaming reply");
    state.execution = Some(exec);

    let mut card = ToolCardState::new("c1".to_owned(), "shell".to_owned());
    "cargo test".clone_into(&mut card.summary);
    card.status = ToolCardStatus::Completed;
    card.duration_ms = Some(150);
    card.push_output(false, "ok\n".to_owned());
    state.tools.insert("c1".to_owned(), card);

    state.shell_jobs.push(BackgroundJobView {
        job_id: "j7".to_owned(),
        call_id: Some("c1".to_owned()),
        command: "tail -f app.log".to_owned(),
        status: "running".to_owned(),
        is_pty: true,
    });
    state.budget.apply(
        4_000,
        Some(16_000),
        Some(12_000),
        Some(25),
        BudgetConfidenceView::Exact,
        "usage".to_owned(),
    );
    state
}

#[test]
fn renders_all_themes_and_terminal_sizes_without_panicking() {
    let mut state = populated_state();
    for theme in ["dark", "light", "bone", "amoled"] {
        state.config.ui.theme = theme.to_owned();
        for (w, h) in [(120, 40), (60, 20), (24, 8)] {
            let area = Rect::new(0, 0, w, h);
            let mut buf = Buffer::empty(area);
            render_state(&state, area, &mut buf);
        }
    }
}

#[test]
fn transcript_hides_internal_and_collapses_reasoning_by_default() {
    let mut state = populated_state();
    let area = Rect::new(0, 0, 120, 40);

    let mut collapsed_buf = Buffer::empty(area);
    render_state(&state, area, &mut collapsed_buf);
    let collapsed = buffer_text(&collapsed_buf);
    assert!(collapsed.contains("North REPL"));
    assert!(collapsed.contains("inspect workspace"));
    assert!(!collapsed.contains("HIDDEN_SENTINEL"));
    assert!(!collapsed.contains("REASONING_BODY_TEXT"));
    assert!(collapsed.contains("ctx 4000/16000 (exact)"));

    let _ = state.toggle_latest_reasoning();
    let mut expanded_buf = Buffer::empty(area);
    render_state(&state, area, &mut expanded_buf);
    let expanded = buffer_text(&expanded_buf);
    assert!(expanded.contains("REASONING_BODY_TEXT"));
}

#[test]
fn renders_overlays_and_reduced_motion_cleanly() {
    let mut state = populated_state();
    state.config.ui.reduced_motion = true;
    state.toast = Some("saved config".to_owned());
    let area = Rect::new(0, 0, 100, 32);

    for overlay in [
        ActiveOverlay::Palette {
            query: String::new(),
            selected: 1,
        },
        ActiveOverlay::Help,
        ActiveOverlay::Diff {
            title: "src/lib.rs".to_owned(),
            old_text: "old line\n".to_owned(),
            new_text: "new line\n".to_owned(),
            split: false,
        },
        ActiveOverlay::Diff {
            title: "src/lib.rs".to_owned(),
            old_text: "old line\n".to_owned(),
            new_text: "new line\n".to_owned(),
            split: true,
        },
        ActiveOverlay::Notice {
            title: "Session Denied".to_owned(),
            message: "forbidden".to_owned(),
        },
    ] {
        state.overlay = overlay;
        let mut buf = Buffer::empty(area);
        render_state(&state, area, &mut buf);
    }
}
