//! Official interactive terminal REPL for North over `NorthClient`.

pub mod app;
pub mod client;
pub mod command;
pub mod config;
pub mod event_loop;
pub mod input;
pub mod keybinds;
pub mod precedence;
pub mod state;
pub mod ui;

use std::path::PathBuf;

/// CLI flags launching the official interactive REPL (`north repl`).
#[derive(Clone, Debug, Default)]
pub struct ReplLaunchArgs {
    /// Optional daemon HTTP(S) origin overriding `repl.toml`.
    pub endpoint: Option<String>,
    /// Optional bearer token env var overriding `repl.toml`.
    pub token_env: Option<String>,
    /// Optional explicit path to `repl.toml`.
    pub config_path: Option<PathBuf>,
    /// Optional session ID to reattach.
    pub session: Option<String>,
    /// Optional conversation ID to reopen.
    pub conversation: Option<String>,
    /// Optional agent override.
    pub agent: Option<String>,
    /// Optional model override (`alias`, `provider::model`, or `provider/model`).
    pub model: Option<String>,
    /// Optional reasoning effort override.
    pub effort: Option<String>,
    /// Optional theme override.
    pub theme: Option<String>,
    /// Force reduced-motion mode.
    pub reduced_motion: bool,
}

/// Runs the interactive North REPL until the user exits or a fatal error occurs.
///
/// # Errors
/// Returns configuration, credential, connection, or terminal I/O errors.
pub async fn run_repl(args: ReplLaunchArgs) -> Result<(), app::ReplError> {
    event_loop::run(args).await
}
