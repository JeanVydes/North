//! Bounded subprocess and file I/O regressions.

use super::support::{R, private_tempdir, read, write};
use north_extension_host::layout::{read_bounded, sha256_file};
use north_extension_host::source::run_command;
use std::time::{Duration, Instant};

#[test]
fn bounded_output_truncates_without_deadlock() -> R {
    let output = run_command(
        "head",
        &["-c", "200000", "/dev/zero"],
        None,
        1024,
        Duration::from_secs(10),
    )?;
    assert!(output.status.success());
    assert!(output.truncated);
    assert_eq!(output.stdout.len(), 1024);
    Ok(())
}

#[test]
fn command_timeout_is_bounded_and_reaped() {
    let started = Instant::now();
    let result = run_command("sleep", &["5"], None, 1024, Duration::from_millis(50));
    assert!(result.is_err());
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn oversized_files_are_rejected_while_reading() -> R {
    let (_tmp, dir) = private_tempdir()?;
    let path = dir.join("big.bin");
    write(&path, &"x".repeat(100 * 1024))?;
    assert!(read_bounded(&path, 1024).is_err());
    assert!(sha256_file(&path, 1024).is_err());
    assert!(sha256_file(&path, 200 * 1024).is_ok());
    Ok(())
}

#[test]
fn timeout_is_bounded_and_terminates_descendants() -> R {
    // A descendant retaining the pipe makes collection incomplete: the
    // result is an explicit error, bounded in time.
    let started = Instant::now();
    let output = run_command(
        "sh",
        &["-c", "sleep 4 & echo started"],
        None,
        1024,
        Duration::from_secs(10),
    );
    assert!(output.is_err(), "incomplete collection must not be success");
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "drain settle must be bounded"
    );

    // The whole owned process group terminates on timeout: the descendant
    // must actually die, not merely stop blocking the caller.
    let (_tmp, dir) = private_tempdir()?;
    let pidfile = dir.join("descendant.pid");
    let pid_arg = pidfile.to_str().ok_or("pidfile path")?;
    let started = Instant::now();
    let result = run_command(
        "sh",
        &["-c", "sleep 30 & echo $! > \"$1\"; wait", "sh", pid_arg],
        None,
        1024,
        Duration::from_millis(150),
    );
    assert!(result.is_err());
    assert!(started.elapsed() < Duration::from_secs(4));
    let pid = read(&pidfile)?.trim().to_owned();
    assert_ne!(pid, "");
    let deadline = Instant::now() + Duration::from_secs(5);
    let proc_entry = format!("/proc/{pid}");
    while std::path::Path::new(&proc_entry).exists() {
        if Instant::now() >= deadline {
            return Err(format!("descendant {pid} survived group termination").into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}
