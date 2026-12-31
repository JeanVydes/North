//! Demand-driven terminal event loop with decoupled input, animation, and polling.

mod clipboard;
mod poll;

use super::ReplLaunchArgs;
use super::app::{ReplError, bootstrap_state, connect_initial, handle_submit, handle_submit_draft};
use super::client::ReplClient;
use super::input::{ReplAction, handle_key, handle_mouse, handle_paste};
use super::state::{ActiveOverlay, ReplState};
use super::ui::render_state_interactive;
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::io::{self, Stdout};
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::time::MissedTickBehavior;

const INPUT_TICK: Duration = Duration::from_millis(16);
const ANIMATION_TICK: Duration = Duration::from_millis(50);
const OBSERVE_INTERVAL: Duration = Duration::from_millis(200);
const IDLE_BG_INTERVAL: Duration = Duration::from_millis(800);
const TOAST_TTL: Duration = Duration::from_secs(5);

/// RAII terminal guard restoring raw mode, alternate screen, and cursor on every exit path.
struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        if let Err(err) = execute!(
            io::stdout(),
            EnterAlternateScreen,
            EnableMouseCapture,
            EnableBracketedPaste
        ) {
            let _ = disable_raw_mode();
            return Err(err);
        }
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = execute!(
            io::stdout(),
            DisableBracketedPaste,
            DisableMouseCapture,
            LeaveAlternateScreen
        );
        let _ = disable_raw_mode();
    }
}

/// Runs the interactive North REPL event loop with demand-driven redraws.
///
/// # Errors
/// Returns configuration, client, or terminal I/O errors.
#[allow(
    clippy::too_many_lines,
    reason = "select loop with input drain and polling"
)]
pub async fn run(args: ReplLaunchArgs) -> Result<(), ReplError> {
    let (mut state, config_path) = bootstrap_state(&args)?;
    let mut client = connect_initial(&mut state, &args).await;

    let _guard = TerminalGuard::enter()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let mut dirty = true;
    let mut last_anim = Instant::now();
    let mut last_observe = Instant::now();
    let mut last_idle_poll = Instant::now();
    let mut idle_poll_ticks: u8 = 0;
    let mut tick = tokio::time::interval(INPUT_TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);

    while !state.should_exit {
        if dirty {
            draw(&mut terminal, &mut state)?;
            dirty = false;
        }
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                handle_cancel_signal(&mut client, &mut state).await;
                dirty = true;
            }
            _ = tick.tick() => {
                // Always drain terminal input first so keystrokes, arrows, and clicks
                // never stall behind background network polling.
                while event::poll(Duration::ZERO)? {
                    let action = match event::read()? {
                        Event::Key(key) => handle_key(&mut state, key),
                        Event::Mouse(mouse) => handle_mouse(&mut state, mouse),
                        Event::Paste(text) => handle_paste(&mut state, &text),
                        Event::Resize(_, _) => ReplAction::Redraw,
                        _ => ReplAction::None,
                    };
                    apply_action(action, &mut client, &mut state, &config_path, &mut last_observe, &mut dirty).await;
                    if state.should_exit {
                        break;
                    }
                }
                if state.should_exit {
                    break;
                }
                if let Some(set_at) = state.toast_set_at
                    && set_at.elapsed() >= TOAST_TTL
                {
                    state.toast = None;
                    state.toast_set_at = None;
                    dirty = true;
                }
                if state.any_tab_streaming()
                    && !state.config.ui.reduced_motion
                    && last_anim.elapsed() >= ANIMATION_TICK
                {
                    last_anim = Instant::now();
                    state.anim_frame = state.anim_frame.wrapping_add(1);
                    dirty = true;
                }
                if state.any_tab_streaming() && last_observe.elapsed() >= OBSERVE_INTERVAL {
                    last_observe = Instant::now();
                    if poll::poll_all_executions(&mut client, &mut state).await {
                        dirty = true;
                    }
                    if let Some(conn) = client.as_mut()
                        && conn.drain_buffered_events(&mut state).await
                    {
                        dirty = true;
                    }
                } else if state.execution.is_none() && last_idle_poll.elapsed() >= IDLE_BG_INTERVAL
                {
                    last_idle_poll = Instant::now();
                    idle_poll_ticks = idle_poll_ticks.wrapping_add(1);
                    let sync_history = idle_poll_ticks.is_multiple_of(3);
                    if poll::poll_idle_background(&mut client, &mut state, sync_history).await {
                        dirty = true;
                    }
                    if let Some(conn) = client.as_mut()
                        && conn.drain_buffered_events(&mut state).await
                    {
                        dirty = true;
                    }
                }
            }
        }
    }

    if let Some(conn) = client {
        conn.shutdown().await;
    }
    Ok(())
}

async fn apply_action(
    action: ReplAction,
    client: &mut Option<ReplClient>,
    state: &mut ReplState,
    config_path: &Path,
    last_observe: &mut Instant,
    dirty: &mut bool,
) {
    if matches!(action, ReplAction::Redraw) {
        *dirty = true;
    } else if !matches!(action, ReplAction::None) {
        dispatch_action(action, client, state, config_path, last_observe, dirty).await;
        if let Some(conn) = client.as_mut() {
            for hex in std::mem::take(&mut state.pending_blob_releases) {
                conn.release_uploaded_blob(&hex).await;
            }
        }
    }
}

async fn dispatch_action(
    action: ReplAction,
    client: &mut Option<ReplClient>,
    state: &mut ReplState,
    config_path: &Path,
    last_observe: &mut Instant,
    dirty: &mut bool,
) {
    match action {
        ReplAction::None | ReplAction::Redraw => {}
        ReplAction::Submit(line) => {
            state.record_history(&line);
            handle_submit(client, state, config_path, &line).await;
            if let Some(conn) = client.as_mut() {
                let _ = conn.drain_buffered_events(state).await;
            }
            if let Some(text) = state.pending_copy.take() {
                let _ = clipboard::copy_osc52(&mut io::stdout(), &text);
            }
            *last_observe = Instant::now()
                .checked_sub(OBSERVE_INTERVAL)
                .unwrap_or_else(Instant::now);
            *dirty = true;
        }
        ReplAction::SubmitDraft => {
            let text = state.draft.expanded_text();
            state.record_history(&text);
            handle_submit_draft(client, state).await;
            if let Some(conn) = client.as_mut() {
                let _ = conn.drain_buffered_events(state).await;
            }
            *last_observe = Instant::now()
                .checked_sub(OBSERVE_INTERVAL)
                .unwrap_or_else(Instant::now);
            *dirty = true;
        }
        ReplAction::PasteClipboard => {
            clipboard::apply_system_clipboard(state);
            *dirty = true;
        }
        ReplAction::CancelOrExit => {
            handle_cancel_signal(client, state).await;
            if let Some(conn) = client.as_mut() {
                let _ = conn.drain_buffered_events(state).await;
            }
            *dirty = true;
        }
        ReplAction::NewTab => {
            super::app::open_new_tab(client, state).await;
            if let Some(conn) = client.as_mut() {
                let _ = conn.drain_buffered_events(state).await;
            }
            *dirty = true;
        }
        ReplAction::OpenConversation(conv_id) => {
            super::app::open_conversation_by_id(client, state, &conv_id).await;
            if let Some(conn) = client.as_mut() {
                let _ = conn.drain_buffered_events(state).await;
            }
            *dirty = true;
        }
        ReplAction::CopyText(text) => {
            let _ = clipboard::copy_osc52(&mut io::stdout(), &text);
            *dirty = true;
        }
        ReplAction::SwitchTab(idx) => {
            if state.switch_to_tab(idx) {
                *dirty = true;
            }
        }
        ReplAction::CloseTab(idx) => {
            if !state.close_tab(idx) {
                state.set_toast("cannot close the only tab");
            }
            *dirty = true;
        }
        ReplAction::Exit => state.should_exit = true,
    }
}

fn draw(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    state: &mut ReplState,
) -> io::Result<()> {
    terminal.draw(|frame| {
        let area = frame.area();
        render_state_interactive(state, area, frame.buffer_mut());
        if matches!(state.overlay, ActiveOverlay::None)
            && let Some((cx, cy)) = state.hit_map.cursor_pos
        {
            frame.set_cursor_position((cx, cy));
        }
    })?;
    Ok(())
}

async fn handle_cancel_signal(client: &mut Option<ReplClient>, state: &mut ReplState) {
    if let (Some(conn), Some(exec)) = (client.as_mut(), state.execution.as_ref()) {
        let exec_id = exec.execution_id.clone();
        match conn.cancel_execution(&exec_id).await {
            Ok(_) => state.set_toast("cancellation requested"),
            Err(err) => state.set_toast(format!("cancel failed: {err}")),
        }
    } else {
        state.should_exit = true;
    }
}
