//! Demand-driven terminal event loop (<= 60fps when animating) with signal-safe restore.

use super::ReplLaunchArgs;
use super::app::{ReplError, bootstrap_state, connect_initial, handle_submit};
use super::client::apply_observe_page;
use super::input::{ReplAction, handle_key};
use super::state::ReplState;
use super::ui::{build_tree, render_state};
use crossterm::event::{self, Event};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::io::{self, Stdout};
use std::time::Duration;

const ACTIVE_FRAME: Duration = Duration::from_millis(16);
const IDLE_POLL: Duration = Duration::from_millis(120);

/// RAII terminal guard restoring raw mode, alternate screen, and cursor on every exit path.
struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        if let Err(err) = execute!(io::stdout(), EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(err);
        }
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
        let _ = disable_raw_mode();
    }
}

/// Runs the interactive North REPL event loop with demand-driven redraws.
///
/// # Errors
/// Returns configuration, client, or terminal I/O errors.
pub async fn run(args: ReplLaunchArgs) -> Result<(), ReplError> {
    let (mut state, config_path) = bootstrap_state(&args)?;
    let mut client = connect_initial(&mut state, &args).await;

    let _guard = TerminalGuard::enter()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let mut dirty = true;
    while !state.should_exit {
        if dirty {
            draw(&mut terminal, &state)?;
            dirty = false;
        }
        let animating = state.execution.is_some() && !state.config.ui.reduced_motion;
        let wait = if animating { ACTIVE_FRAME } else { IDLE_POLL };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                handle_cancel_or_exit(&mut client, &mut state).await;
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
                if let Some(conn) = client.as_mut()
                    && let Some(exec) = state.execution.as_ref()
                {
                    let exec_id = exec.execution_id.clone();
                    let after = exec.cursor;
                    if let Ok(page) = conn.observe_execution(&exec_id, after, 32).await
                        && !page.events.is_empty()
                    {
                        apply_observe_page(&mut state, page);
                        dirty = true;
                    }
                }
                if animating {
                    let size = terminal.size().unwrap_or_default();
                    let area = ratatui::layout::Rect::new(0, 0, size.width, size.height);
                    let mut tree = build_tree(&state, area);
                    let report = tree.tick_report(wait);
                    if report.redraw {
                        dirty = true;
                    }
                }
                if event::poll(Duration::ZERO)?
                    && let Event::Key(key) = event::read()?
                {
                    match handle_key(&mut state, key) {
                        ReplAction::None => {}
                        ReplAction::Redraw => dirty = true,
                        ReplAction::Submit(line) => {
                            handle_submit(&mut client, &mut state, &config_path, &line).await;
                            dirty = true;
                        }
                        ReplAction::CancelOrExit => {
                            handle_cancel_or_exit(&mut client, &mut state).await;
                            dirty = true;
                        }
                        ReplAction::Exit => state.should_exit = true,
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

fn draw(terminal: &mut Terminal<CrosstermBackend<Stdout>>, state: &ReplState) -> io::Result<()> {
    terminal.draw(|frame| {
        let area = frame.area();
        render_state(state, area, frame.buffer_mut());
    })?;
    Ok(())
}

async fn handle_cancel_or_exit(
    client: &mut Option<super::client::ReplClient>,
    state: &mut ReplState,
) {
    if let (Some(conn), Some(exec)) = (client.as_mut(), state.execution.as_ref()) {
        let _ = conn.cancel_execution(&exec.execution_id).await;
        state.toast = Some("cancellation requested".to_owned());
    } else {
        state.should_exit = true;
    }
}
