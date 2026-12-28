//! Block 5 reproducible TOML configuration profile tests with real SIGTERM graceful shutdown.
#![cfg(target_os = "linux")]

use std::{
    error::Error,
    io::{BufRead, BufReader},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Stdio},
};

type Check<T = ()> = Result<T, Box<dyn Error>>;
const TOKEN: &str = "north-config-profile-fixture-token-0001";

fn set_mode_0700(dir: &Path) -> Check {
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}

fn spawn_expect_ready_and_sigterm(toml_path: &Path) -> Check {
    let mut child = Command::new(env!("CARGO_BIN_EXE_northd"))
        .args(["--config", toml_path.to_str().ok_or("utf8")?])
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
    let kill_status = Command::new("kill").args(["-TERM", &pid]).status()?;
    assert!(kill_status.success(), "SIGTERM failed for pid {pid}");
    let status = child.wait()?;
    assert!(
        status.success(),
        "expected clean exit 0 after SIGTERM for {}, got {status:?}",
        toml_path.display()
    );
    Ok(())
}

fn expect_failure(toml_path: &Path, token: Option<&str>) -> Check {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_northd"));
    cmd.args(["--config", toml_path.to_str().ok_or("utf8")?]);
    match token {
        Some(t) => {
            cmd.env("NORTH_DAEMON_TOKEN", t);
        }
        None => {
            cmd.env_remove("NORTH_DAEMON_TOKEN");
        }
    }
    let out = cmd.output()?;
    assert!(
        !out.status.success(),
        "expected failure for {}",
        toml_path.display()
    );
    Ok(())
}

#[test]
fn valid_reproducible_profiles_reach_ready_and_shutdown_cleanly() -> Check {
    let root = tempfile::tempdir()?;
    set_mode_0700(root.path())?;

    // 1. Default volatile memory profile.
    let mem_cfg = root.path().join("memory.toml");
    std::fs::write(
        &mem_cfg,
        "[daemon]\nlisten = \"127.0.0.1:0\"\nprincipal = \"p\"\nscope = \"s\"\n[supervisor]\nparallelism = 2\nrecovery_bound = 8\n",
    )?;
    spawn_expect_ready_and_sigterm(&mem_cfg)?;

    // 2. PersistentMemory with default <path>/raep-journal.
    let pm_dir = root.path().join("pm-default");
    std::fs::create_dir(&pm_dir)?;
    set_mode_0700(&pm_dir)?;
    let pm_cfg = root.path().join("pm_default.toml");
    std::fs::write(
        &pm_cfg,
        format!(
            "[daemon]\nlisten = \"127.0.0.1:0\"\nprincipal = \"p\"\nscope = \"s\"\n[supervisor]\nparallelism = 2\nrecovery_bound = 8\n[storage]\nbackend = \"persistent-memory\"\npath = \"{}\"\n",
            pm_dir.display()
        ),
    )?;
    spawn_expect_ready_and_sigterm(&pm_cfg)?;
    assert!(pm_dir.join("raep-journal").is_dir());

    // 3. PersistentMemory with explicit journal_path and [generation] policy.
    let custom_dir = root.path().join("pm-custom");
    let j_dir = root.path().join("journal-custom");
    std::fs::create_dir(&custom_dir)?;
    std::fs::create_dir(&j_dir)?;
    set_mode_0700(&custom_dir)?;
    set_mode_0700(&j_dir)?;
    let custom_cfg = root.path().join("pm_custom.toml");
    std::fs::write(
        &custom_cfg,
        format!(
            "[daemon]\nlisten = \"127.0.0.1:0\"\nprincipal = \"p\"\nscope = \"s\"\n[supervisor]\nparallelism = 2\nrecovery_bound = 8\n[storage]\nbackend = \"persistent-memory\"\npath = \"{}\"\njournal_path = \"{}\"\n[generation]\nmax_admissions_per_session_generation = 16\nmax_sessionless_admissions_per_generation = 16\nmax_closed_sessions_per_generation = 8\n",
            custom_dir.display(),
            j_dir.display()
        ),
    )?;
    spawn_expect_ready_and_sigterm(&custom_cfg)?;
    assert!(!custom_dir.join("raep-journal").exists());
    assert!(j_dir.join("journal.lock").exists());
    Ok(())
}

#[test]
fn invalid_profiles_fail_closed() -> Check {
    let root = tempfile::tempdir()?;
    set_mode_0700(root.path())?;

    let open_dir = root.path().join("open");
    std::fs::create_dir(&open_dir)?;
    std::fs::set_permissions(&open_dir, std::fs::Permissions::from_mode(0o755))?;
    let c1 = root.path().join("open_dir.toml");
    std::fs::write(
        &c1,
        format!(
            "[daemon]\nlisten = \"127.0.0.1:0\"\nprincipal = \"p\"\nscope = \"s\"\n[supervisor]\nparallelism = 1\nrecovery_bound = 4\n[storage]\nbackend = \"persistent-memory\"\npath = \"{}\"\n",
            open_dir.display()
        ),
    )?;
    expect_failure(&c1, Some(TOKEN))?;

    let c2 = root.path().join("rel.toml");
    std::fs::write(
        &c2,
        "[daemon]\nlisten = \"127.0.0.1:0\"\nprincipal = \"p\"\nscope = \"s\"\n[supervisor]\nparallelism = 1\nrecovery_bound = 4\n[storage]\nbackend = \"persistent-memory\"\npath = \"relative/dir\"\n",
    )?;
    expect_failure(&c2, Some(TOKEN))?;

    let c3 = root.path().join("non_loopback.toml");
    std::fs::write(
        &c3,
        "[daemon]\nlisten = \"0.0.0.0:0\"\nprincipal = \"p\"\nscope = \"s\"\n[supervisor]\nparallelism = 1\nrecovery_bound = 4\n",
    )?;
    expect_failure(&c3, Some(TOKEN))?;

    let c4 = root.path().join("mem.toml");
    std::fs::write(
        &c4,
        "[daemon]\nlisten = \"127.0.0.1:0\"\nprincipal = \"p\"\nscope = \"s\"\n[supervisor]\nparallelism = 1\nrecovery_bound = 4\n",
    )?;
    expect_failure(&c4, Some("short"))?;
    expect_failure(&c4, None)?;

    let c5 = root.path().join("unknown.toml");
    std::fs::write(
        &c5,
        "[daemon]\nlisten = \"127.0.0.1:0\"\nprincipal = \"p\"\nscope = \"s\"\n[supervisor]\nparallelism = 1\nrecovery_bound = 4\n[extra]\nfoo = 1\n",
    )?;
    expect_failure(&c5, Some(TOKEN))?;
    Ok(())
}
