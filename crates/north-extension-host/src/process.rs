//! Bounded external command execution without a shell.

use crate::error::{HostError, SourceError};
use std::io::Read;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// Bounded output captured from one external command.
#[derive(Clone, Debug)]
pub struct CommandOutput {
    /// Process exit status.
    pub status: ExitStatus,
    /// Retained standard output, bounded by the caller's limit.
    pub stdout: Vec<u8>,
    /// Whether standard output exceeded the retained bound.
    pub truncated: bool,
}

fn allowed_env() -> Vec<(&'static str, String)> {
    const KEYS: [&str; 8] = [
        "PATH",
        "HOME",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "TMPDIR",
        "USER",
        "LANG",
        "LC_ALL",
    ];
    let mut out = Vec::new();
    for key in KEYS {
        if let Ok(value) = std::env::var(key) {
            out.push((key, value));
        }
    }
    out
}

/// Runs one validated external command without a shell, retaining bounded
/// output while always draining both streams, with a bounded lifetime.
///
/// # Errors
/// Returns a typed host error when the command cannot be spawned or times out.
pub fn run_command(
    program: &str,
    args: &[&str],
    dir: Option<&Path>,
    stdout_limit: usize,
    timeout: Duration,
) -> Result<CommandOutput, HostError> {
    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in allowed_env() {
        command.env(key, value);
    }
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    let mut child = command
        .spawn()
        .map_err(|_| HostError::Source(SourceError::CommandFailed("spawn")))?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_thread = stdout_pipe.map(|reader| drain(reader, stdout_limit));
    let stderr_thread = stderr_pipe.map(|reader| drain(reader, 64 * 1024));
    let deadline = Instant::now().checked_add(timeout);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let expired = deadline.is_some_and(|limit| Instant::now() >= limit);
                if expired {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(handle) = stdout_thread {
                        let _ = handle.join();
                    }
                    return Err(HostError::Source(SourceError::CommandFailed("timeout")));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(HostError::Source(SourceError::CommandFailed("wait")));
            }
        }
    };
    let (stdout, truncated) = match stdout_thread {
        Some(handle) => handle.join().unwrap_or_default(),
        None => (Vec::new(), false),
    };
    if let Some(handle) = stderr_thread {
        let _ = handle.join();
    }
    Ok(CommandOutput {
        status,
        stdout,
        truncated,
    })
}

fn drain<R: Read + Send + 'static>(
    mut reader: R,
    limit: usize,
) -> std::thread::JoinHandle<(Vec<u8>, bool)> {
    std::thread::spawn(move || {
        let mut retained: Vec<u8> = Vec::new();
        let mut truncated = false;
        let mut buffer = vec![0_u8; 8192];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    let chunk = buffer.get(..read).unwrap_or_default();
                    if let Some(room) = limit.checked_sub(retained.len()) {
                        let keep = room.min(chunk.len());
                        if let Some(kept) = chunk.get(..keep) {
                            retained.extend_from_slice(kept);
                        }
                        if keep < chunk.len() {
                            truncated = true;
                        }
                    } else {
                        truncated = true;
                    }
                }
            }
        }
        (retained, truncated)
    })
}

pub(crate) fn success_text(
    output: &CommandOutput,
    label: &'static str,
) -> Result<String, HostError> {
    if !output.status.success() {
        return Err(HostError::Source(SourceError::CommandFailed(label)));
    }
    if output.truncated {
        return Err(HostError::Source(SourceError::LimitExceeded));
    }
    String::from_utf8(output.stdout.clone())
        .map_err(|_| HostError::Source(SourceError::CommandFailed(label)))
}

/// Reads typed Cargo metadata for one manifest path.
///
/// # Errors
/// Returns a typed host error when Cargo metadata cannot be produced or parsed.
pub fn cargo_metadata(
    manifest_path: &Path,
    no_deps: bool,
) -> Result<crate::source::CargoMetadata, HostError> {
    let manifest = manifest_path
        .to_str()
        .ok_or(HostError::Source(SourceError::CommandFailed("metadata")))?;
    let mut args = vec![
        "metadata",
        "--format-version",
        "1",
        "--manifest-path",
        manifest,
    ];
    if no_deps {
        args.push("--no-deps");
    }
    let output = run_command(
        "cargo",
        &args,
        None,
        8 * 1024 * 1024,
        Duration::from_secs(120),
    )?;
    let text = success_text(&output, "metadata")?;
    serde_json::from_str(&text)
        .map_err(|_| HostError::Source(SourceError::CommandFailed("metadata-parse")))
}
