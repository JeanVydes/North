//! Demand-driven terminal event loop with decoupled animation & observation polling.

use super::ReplLaunchArgs;
use super::app::{ReplError, bootstrap_state, connect_initial, handle_submit};
use super::client::{ReplClientError, apply_observe_page};
use super::input::{ReplAction, handle_key, handle_mouse};
use super::state::{ActiveOverlay, ReplState};
use super::ui::render_state_interactive;
use crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::io::{self, Stdout};
use std::time::{Duration, Instant};

const ANIMATION_TICK: Duration = Duration::from_millis(50);
const IDLE_POLL: Duration = Duration::from_millis(60);
const OBSERVE_INTERVAL: Duration = Duration::from_millis(200);
const TOAST_TTL: Duration = Duration::from_secs(5);
const MAX_OBSERVE_ERRORS: u8 = 5;

/// RAII terminal guard restoring raw mode, alternate screen, and cursor on every exit path.
struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        if let Err(err) = execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture) {
            let _ = disable_raw_mode();
            return Err(err);
        }
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), DisableMouseCapture, LeaveAlternateScreen);
        let _ = disable_raw_mode();
    }
}

/// Runs the interactive North REPL event loop with demand-driven redraws.
///
/// # Errors
/// Returns configuration, client, or terminal I/O errors.
#[allow(
    clippy::too_many_lines,
    reason = "single select loop coordinating signals, observations, animation ticks, and keyboard/mouse input"
)]
pub async fn run(args: ReplLaunchArgs) -> Result<(), ReplError> {
    let (mut state, config_path) = bootstrap_state(&args)?;
    let mut client = connect_initial(&mut state, &args).await;

    let _guard = TerminalGuard::enter()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let mut dirty = true;
    let mut last_observe = Instant::now();
    let mut observe_errors: u8 = 0;

    while !state.should_exit {
        if dirty {
            draw(&mut terminal, &mut state)?;
            dirty = false;
        }
        let animating = state.execution.is_some() && !state.config.ui.reduced_motion;
        let wait = if animating { ANIMATION_TICK } else { IDLE_POLL };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                handle_cancel_signal(&mut client, &mut state).await;
                dirty = true;
            }
            res = async {
                if let Some(conn) = client.as_mut() {
                    conn.drain_next_event(&mut state).await
                } else {
                    std::future::pending().await
                }
            } => {
                if matches!(res, Ok(true)) {
                    dirty = true;
                }
            }
            () = tokio::time::sleep(wait) => {
                if let Some(set_at) = state.toast_set_at
                    && set_at.elapsed() >= TOAST_TTL
                {
                    state.toast = None;
                    state.toast_set_at = None;
                    dirty = true;
                }
                if animating {
                    state.anim_frame = state.anim_frame.wrapping_add(1);
                    dirty = true;
                }
                if state.execution.is_some() && last_observe.elapsed() >= OBSERVE_INTERVAL {
                    last_observe = Instant::now();
                    if poll_execution(&mut client, &mut state, &mut observe_errors).await {
                        dirty = true;
                    }
                }
                while event::poll(Duration::ZERO)? {
                    match event::read()? {
                        Event::Key(key) => match handle_key(&mut state, key) {
                            ReplAction::None => {}
                            ReplAction::Redraw => dirty = true,
                            ReplAction::Submit(line) => {
                                state.record_history(&line);
                                handle_submit(&mut client, &mut state, &config_path, &line).await;
                                last_observe = Instant::now()
                                    .checked_sub(OBSERVE_INTERVAL)
                                    .unwrap_or_else(Instant::now);
                                observe_errors = 0;
                                dirty = true;
                            }
                            ReplAction::CancelOrExit => {
                                handle_cancel_signal(&mut client, &mut state).await;
                                dirty = true;
                            }
                            ReplAction::Exit => state.should_exit = true,
                        },
                        Event::Mouse(mouse) => match handle_mouse(&mut state, mouse) {
                            ReplAction::None => {}
                            ReplAction::Redraw => dirty = true,
                            ReplAction::Submit(line) => {
                                state.record_history(&line);
                                handle_submit(&mut client, &mut state, &config_path, &line).await;
                                last_observe = Instant::now()
                                    .checked_sub(OBSERVE_INTERVAL)
                                    .unwrap_or_else(Instant::now);
                                observe_errors = 0;
                                dirty = true;
                            }
                            ReplAction::CancelOrExit => {
                                handle_cancel_signal(&mut client, &mut state).await;
                                dirty = true;
                            }
                            ReplAction::Exit => state.should_exit = true,
                        },
                        Event::Resize(_, _) => dirty = true,
                        _ => {}
                    }
                    if state.should_exit {
                        break;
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

async fn poll_execution(
    client: &mut Option<super::client::ReplClient>,
    state: &mut ReplState,
    observe_errors: &mut u8,
) -> bool {
    let (Some(conn), Some(exec)) = (client.as_mut(), state.execution.as_ref()) else {
        return false;
    };
    let exec_id = exec.execution_id.clone();
    let after = exec.cursor;
    match conn.observe_execution(&exec_id, after, 128).await {
        Ok(page) => {
            *observe_errors = 0;
            if !page.events.is_empty() || page.termination.is_some() {
                let should_sync = apply_observe_page(state, page);
                if should_sync && let Some(conv_id) = state.conversation.conversation_id.clone() {
                    let replace = state.execution.is_none();
                    let _ = conn.sync_conversation(state, &conv_id, replace).await;
                }
                if state.execution.is_none()
                    && let Some(conv_id) = state.conversation.conversation_id.clone()
                    && let Ok(Some(next_id)) = conn.active_execution(&conv_id).await
                {
                    state.execution = Some(super::state::ActiveExecutionState::new(next_id));
                }
                return true;
            }
            false
        }
        Err(ReplClientError::Denied(msg)) => {
            state.execution = None;
            state.set_toast(format!("observe denied: {msg}"));
            *observe_errors = 0;
            true
        }
        Err(err) => {
            *observe_errors = observe_errors.saturating_add(1);
            if *observe_errors >= MAX_OBSERVE_ERRORS {
                state.execution = None;
                state.set_toast(format!("stream lost: {err}"));
                *observe_errors = 0;
            }
            true
        }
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

async fn handle_cancel_signal(
    client: &mut Option<super::client::ReplClient>,
    state: &mut ReplState,
) {
    if let (Some(conn), Some(exec)) = (client.as_mut(), state.execution.as_ref()) {
        let _ = conn.cancel_execution(&exec.execution_id).await;
        state.set_toast("cancellation requested");
    } else {
        state.should_exit = true;
    }
}
