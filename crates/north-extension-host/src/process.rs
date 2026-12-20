//! Bounded external command execution without a shell.

use crate::error::{HostError, SourceError};
use std::io::Read;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

#[cfg(unix)]
fn terminate_group(pid: u32) -> bool {
    use rustix::process::{Pid, Signal};
    match i32::try_from(pid).ok().and_then(Pid::from_raw) {
        Some(group) => rustix::process::kill_process_group(group, Signal::KILL).is_ok(),
        None => false,
    }
}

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

/// Longest time spent collecting inherited pipe output after the direct
/// child ended. Descendants retaining a pipe cannot block the caller.
const DRAIN_BOUND: Duration = Duration::from_secs(2);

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
/// On Unix the child owns a new process group, so its descendants stay
/// grouped with it. Output is drained by bounded workers that communicate
/// through a channel: when a descendant keeps a pipe open past the direct
/// child's end (or a timeout), the caller waits at most the drain bound and
/// returns instead of joining indefinitely.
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
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // The child leads its own process group; signal delivery and cleanup
        // for administrative subprocesses stay bounded to that group.
        command.process_group(0);
    }
    let mut child = command
        .spawn()
        .map_err(|_| HostError::Source(SourceError::CommandFailed("spawn")))?;
    let (sender, receiver) = mpsc::channel();
    let stdout_worker = child
        .stdout
        .take()
        .map(|reader| spawn_drain(reader, stdout_limit, Stream::Out, sender.clone()));
    let stderr_worker = child
        .stderr
        .take()
        .map(|reader| spawn_drain(reader, 64 * 1024, Stream::Err, sender));
    let deadline = Instant::now().checked_add(timeout);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let expired = deadline.is_some_and(|limit| Instant::now() >= limit);
                if expired {
                    // The child leads its own group: terminate the whole
                    // administrative subprocess tree, then settle readers
                    // within the bound.
                    #[cfg(unix)]
                    let _ = terminate_group(child.id());
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = collect(&receiver, 2);
                    return Err(HostError::Source(SourceError::CommandFailed("timeout")));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = collect(&receiver, 2);
                return Err(HostError::Source(SourceError::CommandFailed("wait")));
            }
        }
    };
    let collected = collect(&receiver, 2);
    // Workers that outlive the bound end when the retained pipe closes;
    // they are never joined indefinitely.
    drop(stdout_worker);
    drop(stderr_worker);
    if collected.len() < 2 {
        // Incomplete collection is an explicit failure, never empty success.
        return Err(HostError::Source(SourceError::CommandFailed("output")));
    }
    let stdout = collected
        .iter()
        .find(|(stream, _, _)| *stream == Stream::Out)
        .map(|(_, bytes, _)| bytes.clone())
        .unwrap_or_default();
    let truncated = collected
        .iter()
        .any(|(stream, _, truncated)| *stream == Stream::Out && *truncated);
    Ok(CommandOutput {
        status,
        stdout,
        truncated,
    })
}

/// Which inherited stream one drain result belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stream {
    Out,
    Err,
}

fn collect(
    receiver: &Receiver<(Stream, Vec<u8>, bool)>,
    expected: usize,
) -> Vec<(Stream, Vec<u8>, bool)> {
    let mut results = Vec::with_capacity(expected);
    while results.len() < expected {
        match receiver.recv_timeout(DRAIN_BOUND) {
            Ok(result) => results.push(result),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
        }
    }
    results
}

fn spawn_drain<R: Read + Send + 'static>(
    mut reader: R,
    limit: usize,
    stream: Stream,
    sender: mpsc::Sender<(Stream, Vec<u8>, bool)>,
) -> std::thread::JoinHandle<()> {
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
        let _ = sender.send((stream, retained, truncated));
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
