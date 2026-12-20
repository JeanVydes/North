//! Daemon process control for the inference services test.

use super::support::{R, TOKEN};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

/// Real `northd` binary of this workspace.
pub(super) fn northd() -> R<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(deps) = exe.parent()
        && let Some(profile) = deps.parent()
    {
        candidates.push(profile.join("northd"));
    }
    if let Ok(root) = super::support::workspace_root() {
        candidates.push(root.join("target").join("debug").join("northd"));
    }
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .ok_or_else(|| "northd binary not found".into())
}

/// One running daemon with its stderr lines.
pub(super) struct Daemon {
    child: Child,
    lines: Receiver<String>,
}

pub(super) fn spawn(binary: &Path, config: &Path) -> R<Daemon> {
    let mut child = Command::new(binary)
        .arg("--config")
        .arg(config)
        .env("NORTH_DAEMON_TOKEN", TOKEN)
        .env("OPENAI_API_KEY", "fixture-key")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let stderr = child.stderr.take().ok_or("stderr pipe")?;
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        use std::io::{BufRead, BufReader};
        for line in BufReader::new(stderr).lines() {
            match line {
                Ok(text) => {
                    if sender.send(text).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    Ok(Daemon {
        child,
        lines: receiver,
    })
}

impl Daemon {
    pub(super) fn wait_ready(&mut self) -> R {
        let deadline = Instant::now()
            .checked_add(Duration::from_secs(180))
            .ok_or("deadline")?;
        let mut seen: Vec<String> = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!("readiness timeout: {}", seen.join(" | ")).into());
            }
            match self.lines.recv_timeout(remaining) {
                Ok(line) => {
                    if line.contains("ready http://") {
                        return Ok(());
                    }
                    seen.push(line);
                }
                Err(error) => {
                    seen.extend(self.lines.try_iter());
                    let status = self.child.try_wait();
                    return Err(format!(
                        "daemon exited: {error}; status {status:?}: {}",
                        seen.join(" | ")
                    )
                    .into());
                }
            }
        }
    }

    pub(super) fn drain(&self) -> Vec<String> {
        self.lines.try_iter().collect()
    }

    pub(super) fn terminate(&mut self) -> R<ExitStatus> {
        let status = Command::new("kill")
            .args(["-TERM", &self.child.id().to_string()])
            .status()?;
        if !status.success() {
            return Err("kill failed".into());
        }
        let deadline = Instant::now()
            .checked_add(Duration::from_secs(120))
            .ok_or("deadline")?;
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Ok(status);
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                return Err("daemon did not exit".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub(super) fn wait_failed(&mut self) -> R<ExitStatus> {
        let deadline = Instant::now()
            .checked_add(Duration::from_secs(120))
            .ok_or("deadline")?;
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Ok(status);
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                return Err("daemon did not fail in time".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Waits for one file to appear, bounded.
pub(super) fn await_file(path: &Path, limit: Duration) -> R {
    let deadline = Instant::now().checked_add(limit).ok_or("deadline")?;
    while !path.is_file() {
        if Instant::now() >= deadline {
            return Err(format!("timed out waiting for {}", path.display()).into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}
