//! B4-01 & B5-05 security tests for pre-existing default and explicit RAEP journal paths.
#![cfg(target_os = "linux")]

use std::{
    error::Error,
    io::{BufRead, BufReader},
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::{Command, Stdio},
};

type Check<T = ()> = Result<T, Box<dyn Error>>;
const TOKEN: &str = "north-journal-security-fixture-token-01";

fn set_mode(dir: &Path, mode: u32) -> Check {
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode))?;
    Ok(())
}

fn config_toml(storage: &Path, journal: Option<&Path>) -> String {
    let extra = journal.map_or_else(String::new, |j| {
        format!("journal_path = \"{}\"\n", j.display())
    });
    format!(
        "[daemon]\nlisten = \"127.0.0.1:0\"\nprincipal = \"p\"\nscope = \"s\"\n\
         [supervisor]\nparallelism = 1\nrecovery_bound = 4\n\
         [storage]\nbackend = \"persistent-memory\"\npath = \"{}\"\n{extra}",
        storage.display()
    )
}

fn run_expect_fail(cfg: &Path) -> Check {
    let out = Command::new(env!("CARGO_BIN_EXE_northd"))
        .args(["--config", cfg.to_str().ok_or("utf8")?])
        .env("NORTH_DAEMON_TOKEN", TOKEN)
        .output()?;
    assert!(
        !out.status.success(),
        "expected failure for {}",
        cfg.display()
    );
    Ok(())
}

fn spawn_ready_then_sigterm(cfg: &Path) -> Check {
    let mut child = Command::new(env!("CARGO_BIN_EXE_northd"))
        .args(["--config", cfg.to_str().ok_or("utf8")?])
        .env("NORTH_DAEMON_TOKEN", TOKEN)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stderr = child.stderr.take().ok_or("stderr")?;
    let mut line = String::new();
    BufReader::new(stderr).read_line(&mut line)?;
    assert!(
        line.starts_with("northd: ready http://127.0.0.1:"),
        "got {line:?}"
    );
    let pid = child.id().to_string();
    assert!(
        Command::new("kill")
            .args(["-TERM", &pid])
            .status()?
            .success()
    );
    assert!(child.wait()?.success());
    Ok(())
}

#[test]
fn default_and_explicit_journal_paths_enforce_private_permissions_and_preserve_files() -> Check {
    let root = tempfile::tempdir()?;
    set_mode(root.path(), 0o700)?;

    // 1. Pre-existing default raep-journal with mode 0755 is rejected and untouched.
    let s1 = root.path().join("s1");
    let j1 = s1.join("raep-journal");
    std::fs::create_dir_all(&j1)?;
    set_mode(&s1, 0o700)?;
    set_mode(&j1, 0o755)?;
    let sentinel1 = j1.join("sentinel.txt");
    std::fs::write(&sentinel1, "keep-me")?;
    let c1 = root.path().join("c1.toml");
    std::fs::write(&c1, config_toml(&s1, None))?;
    run_expect_fail(&c1)?;
    assert_eq!(std::fs::read_to_string(&sentinel1)?, "keep-me");

    // 2. Pre-existing default raep-journal with mode 0700 succeeds cleanly.
    let s2 = root.path().join("s2");
    let j2 = s2.join("raep-journal");
    std::fs::create_dir_all(&j2)?;
    set_mode(&s2, 0o700)?;
    set_mode(&j2, 0o700)?;
    let c2 = root.path().join("c2.toml");
    std::fs::write(&c2, config_toml(&s2, None))?;
    spawn_ready_then_sigterm(&c2)?;

    // 3. Default raep-journal as symlink to external dir is rejected and target preserved.
    let s3 = root.path().join("s3");
    let ext = root.path().join("ext");
    std::fs::create_dir_all(&s3)?;
    std::fs::create_dir_all(&ext)?;
    set_mode(&s3, 0o700)?;
    set_mode(&ext, 0o700)?;
    let sentinel3 = ext.join("external.txt");
    std::fs::write(&sentinel3, "external")?;
    symlink(&ext, s3.join("raep-journal"))?;
    let c3 = root.path().join("c3.toml");
    std::fs::write(&c3, config_toml(&s3, None))?;
    run_expect_fail(&c3)?;
    assert_eq!(std::fs::read_to_string(&sentinel3)?, "external");

    // 4. Explicit journal_path with mode 0755 is rejected.
    let s4 = root.path().join("s4");
    let j4 = root.path().join("j4");
    std::fs::create_dir_all(&s4)?;
    std::fs::create_dir_all(&j4)?;
    set_mode(&s4, 0o700)?;
    set_mode(&j4, 0o755)?;
    let c4 = root.path().join("c4.toml");
    std::fs::write(&c4, config_toml(&s4, Some(&j4)))?;
    run_expect_fail(&c4)?;

    // 5. Explicit journal_path equal to storage path is rejected.
    let s5 = root.path().join("s5");
    std::fs::create_dir_all(&s5)?;
    set_mode(&s5, 0o700)?;
    let c5 = root.path().join("c5.toml");
    std::fs::write(&c5, config_toml(&s5, Some(&s5)))?;
    run_expect_fail(&c5)?;
    Ok(())
}

#[test]
fn journal_lock_contention_and_corrupt_journal_fail_closed_without_fallback() -> Check {
    let root = tempfile::tempdir()?;
    set_mode(root.path(), 0o700)?;

    // Lock contention: second northd fails before readiness.
    let s1 = root.path().join("lock_s");
    std::fs::create_dir_all(&s1)?;
    set_mode(&s1, 0o700)?;
    let c1 = root.path().join("lock.toml");
    std::fs::write(&c1, config_toml(&s1, None))?;
    let mut first = Command::new(env!("CARGO_BIN_EXE_northd"))
        .args(["--config", c1.to_str().ok_or("utf8")?])
        .env("NORTH_DAEMON_TOKEN", TOKEN)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut line = String::new();
    BufReader::new(first.stderr.take().ok_or("stderr")?).read_line(&mut line)?;
    assert!(line.starts_with("northd: ready http://127.0.0.1:"));
    let second_res = run_expect_fail(&c1);
    let _ = Command::new("kill")
        .args(["-TERM", &first.id().to_string()])
        .status();
    let _ = first.wait();
    second_res?;

    // Corrupt journal file is rejected before readiness and never overwritten.
    let s2 = root.path().join("corrupt_s");
    let j2 = s2.join("raep-journal");
    std::fs::create_dir_all(&j2)?;
    set_mode(&s2, 0o700)?;
    set_mode(&j2, 0o700)?;
    let wal = j2.join("wal.log");
    std::fs::write(&wal, b"{corrupt-not-json\n")?;
    let c2 = root.path().join("corrupt.toml");
    std::fs::write(&c2, config_toml(&s2, None))?;
    run_expect_fail(&c2)?;
    assert_eq!(std::fs::read(&wal)?, b"{corrupt-not-json\n");
    Ok(())
}
