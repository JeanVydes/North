//! Bounded subprocess and file I/O regressions.

use super::support::{R, private_tempdir, write};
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
fn timeout_is_bounded_when_a_descendant_holds_the_pipe() -> R {
    let started = Instant::now();
    let output = run_command(
        "sh",
        &["-c", "sleep 4 & echo started"],
        None,
        1024,
        Duration::from_secs(10),
    )?;
    assert!(output.status.success());
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "drain join must be bounded"
    );

    let started = Instant::now();
    let result = run_command(
        "sh",
        &["-c", "sleep 4 & wait"],
        None,
        1024,
        Duration::from_millis(100),
    );
    assert!(result.is_err());
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "timeout must return bounded"
    );
    Ok(())
}
