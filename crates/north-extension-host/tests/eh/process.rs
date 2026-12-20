//! Real daemon/CLI process helpers for the end-to-end acceptance case.

use super::support::{R, north_root};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
fn find_binary(name: &str) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(deps) = exe.parent()
        && let Some(profile) = deps.parent()
    {
        candidates.push(profile.join(name));
    }
    if let Ok(target) = std::env::var("CARGO_TARGET_DIR") {
        candidates.push(PathBuf::from(target).join("debug").join(name));
    }
    if let Ok(root) = north_root() {
        candidates.push(root.join("target").join("debug").join(name));
    }
    candidates.into_iter().find(|path| path.is_file())
}

fn build_binaries() -> R {
    let root = north_root()?;
    let manifest = root.join("Cargo.toml");
    let manifest_text = manifest.to_str().ok_or("manifest path")?;
    let status = Command::new(env!("CARGO"))
        .args([
            "build",
            "-p",
            "north-daemon",
            "-p",
            "north-cli",
            "--manifest-path",
            manifest_text,
        ])
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err("workspace binary build failed".into())
    }
}

pub(super) fn northd() -> R<PathBuf> {
    if let Some(path) = find_binary("northd") {
        Ok(path)
    } else {
        build_binaries()?;
        find_binary("northd").ok_or_else(|| "northd binary not found".into())
    }
}

pub(super) fn north_cli() -> R<PathBuf> {
    if let Some(path) = find_binary("north") {
        Ok(path)
    } else {
        build_binaries()?;
        find_binary("north").ok_or_else(|| "north binary not found".into())
    }
}

pub(super) fn run_git(dir: &Path, args: &[&str]) -> R<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "git {args:?} failed: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

pub(super) fn init_git_repo(dir: &Path) -> R<String> {
    fs::create_dir_all(dir)?;
    run_git(dir, &["init", "--quiet"])?;
    run_git(dir, &["config", "user.email", "north-test@example.invalid"])?;
    run_git(dir, &["config", "user.name", "North Test"])?;
    run_git(dir, &["add", "-A"])?;
    run_git(dir, &["commit", "--quiet", "-m", "fixture"])?;
    let rev = run_git(dir, &["rev-parse", "HEAD"])?;
    if rev.len() == 40 {
        Ok(rev)
    } else {
        Err(format!("unexpected revision {rev}").into())
    }
}

pub(super) fn copy_tree(source: &Path, target: &Path) -> R {
    fs::create_dir_all(target)?;
    let mut entries: Vec<PathBuf> = fs::read_dir(source)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    entries.sort();
    for entry in entries {
        let name = entry
            .file_name()
            .map(std::ffi::OsStr::to_os_string)
            .ok_or("entry name")?;
        if name == "target" || name == ".git" {
            continue;
        }
        let dest = target.join(&name);
        if entry.is_dir() {
            copy_tree(&entry, &dest)?;
        } else {
            fs::copy(&entry, &dest)?;
        }
    }
    Ok(())
}

/// Copies the current North candidate into an isolated Git repository.
pub(super) fn snapshot_north_source(parent: &Path) -> R<(PathBuf, String)> {
    let root = north_root()?;
    let repo = parent.join("north-source");
    copy_tree(&root, &repo)?;
    let rev = init_git_repo(&repo)?;
    Ok((repo, rev))
}

pub(super) struct Daemon {
    pub(super) child: Child,
    lines: Receiver<String>,
}

pub(super) fn spawn_daemon(binary: &Path, config: &Path) -> R<Daemon> {
    let mut child = Command::new(binary)
        .arg("--config")
        .arg(config)
        .env(
            "NORTH_DAEMON_TOKEN",
            "north-fixture-only-control-secret-00001",
        )
        .env_remove("OPENAI_API_KEY")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stderr = child.stderr.take().ok_or("stderr pipe")?;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        use std::io::{BufRead, BufReader};
        for line in BufReader::new(stderr).lines() {
            match line {
                Ok(text) => {
                    if tx.send(text).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    Ok(Daemon { child, lines: rx })
}

impl Daemon {
    pub(super) fn wait_ready(&mut self, seconds: u64) -> R<String> {
        let deadline = Instant::now()
            .checked_add(Duration::from_secs(seconds))
            .ok_or("deadline overflow")?;
        let mut seen: Vec<String> = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(
                    format!("daemon readiness timed out; stderr: {}", seen.join(" | ")).into(),
                );
            }
            match self.lines.recv_timeout(remaining) {
                Ok(line) => {
                    if line.contains("ready http://") {
                        return Ok(line);
                    }
                    seen.push(line);
                }
                Err(error) => {
                    seen.extend(self.lines.try_iter());
                    let status = self.child.try_wait();
                    return Err(format!(
                        "daemon exited before ready: {error}; status: {status:?}; stderr: {}",
                        seen.join(" | ")
                    )
                    .into());
                }
            }
        }
    }

    pub(super) fn signal(&self, name: &str) -> R {
        let status = Command::new("kill")
            .args([&format!("-{name}"), &self.child.id().to_string()])
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("kill -{name} failed").into())
        }
    }

    pub(super) fn wait_exit(&mut self, seconds: u64) -> R<ExitStatus> {
        let deadline = Instant::now()
            .checked_add(Duration::from_secs(seconds))
            .ok_or("deadline overflow")?;
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Ok(status);
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                return Err("daemon exit timed out".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

pub(super) fn run_output(
    binary: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
) -> R<(ExitStatus, String, String)> {
    let mut command = Command::new(binary);
    command.args(args);
    for (key, value) in envs {
        command.env(key, value);
    }
    let output = command.output()?;
    Ok((
        output.status,
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

pub(super) fn start_ready(config: &Path) -> R<(Daemon, String)> {
    let mut daemon = spawn_daemon(&northd()?, config)?;
    let line = daemon
        .wait_ready(120)
        .map_err(|error| format!("{} for {}", error, config.display()))?;
    let address = line
        .split("http://")
        .nth(1)
        .map(|text| text.trim().to_owned())
        .ok_or("ready address")?;
    Ok((daemon, address))
}

pub(super) fn stop_daemon(daemon: &mut Daemon, signal: &str) -> R {
    daemon.signal(signal)?;
    let status = daemon.wait_exit(60)?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("daemon exited with {status} after {signal}").into())
    }
}
