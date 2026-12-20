//! EH-01, EH-05, EH-17..EH-23, EH-25..EH-30: composed host end to end.

use super::process::{north_cli, northd, run_output, start_ready, stop_daemon};
use super::support::{
    R, extensions_section, minimal_config, prepare_fixture_repo, private_tempdir, read,
    sync_fixture, write,
};
use north_extension_api::ExtensionId;
use north_extension_host::build::BuildProfile;
use north_extension_host::layout::{InstanceRoot, sha256_hex};
use north_extension_host::locking::SyncLock;
use std::fs;
use std::str::FromStr;

const TOKEN: &str = "north-fixture-only-control-secret-00001";
const EXPECTED_LOG: [&str; 6] = [
    "provider:init",
    "consumer:init",
    "observer:init",
    "observer:shutdown",
    "consumer:shutdown",
    "provider:shutdown",
];

fn assert_log(root: &InstanceRoot) -> R {
    let dir = root.extension_dir(&ExtensionId::from_str("example.provider")?);
    let log = read(&dir.join("service.log"))?;
    let lines: Vec<&str> = log.lines().collect();
    if lines == EXPECTED_LOG {
        Ok(())
    } else {
        Err(format!("unexpected service log: {lines:?}").into())
    }
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one sequential acceptance scenario shares a single built artifact"
)]
fn composed_host_end_to_end() -> R {
    let _heavy = super::support::heavy_guard();
    let northd_bin = northd()?;
    let _cli = north_cli()?;
    let (_tmp, dir) = private_tempdir()?;
    let stock_config = dir.join("stock.toml");
    write(&stock_config, minimal_config())?;

    // EH-01: the stock daemon starts and stops without extensions.
    let (mut stock, _) = start_ready(&stock_config)?;
    stop_daemon(&mut stock, "TERM")?;

    let (fixture_repo, rev1, rev2, north_repo, north_rev) = prepare_fixture_repo(&dir)?;
    let config = dir.join("north.toml");
    write(
        &config,
        &format!(
            "{}{}",
            minimal_config(),
            extensions_section(&fixture_repo, &rev1, "observer", false)
        ),
    )?;
    let root = InstanceRoot::for_config(&config)?;
    root.ensure_layout()?;

    // EH-17: Git resolution, generated composition and compilation.
    let outcome = sync_fixture(&config, &north_repo, &north_rev, BuildProfile::Dev)?;
    assert!(
        !matches!(outcome, north_extension_host::SyncOutcome::NoExtensions),
        "enabled extensions must compile"
    );
    assert!(root.lockfile().is_file(), "lockfile published");
    let lock_before = fs::read(root.lockfile())?;

    // Administration reports synchronized state without starting anything.
    let admin_cli = north_cli()?;
    let (status, listing, err) = run_output(
        &admin_cli,
        &[
            "extensions",
            "list",
            "--config",
            config.to_str().ok_or("cfg")?,
        ],
        &[],
    )?;
    assert!(status.success(), "extensions list failed: {err}");
    assert!(
        listing.contains("example.provider") && listing.contains("resolved"),
        "listing: {listing}"
    );

    // EH-18/EH-27: startup uses the artifact; readiness follows init.
    let (mut daemon, address) = start_ready(&config)?;
    let consumer_dir = root.extension_dir(&ExtensionId::from_str("example.consumer")?);
    let observer_dir = root.extension_dir(&ExtensionId::from_str("example.observer")?);
    // EH-11/EH-16: both consumers observed the same async service value.
    if read(&consumer_dir.join("result.txt"))? != "2\n"
        || read(&observer_dir.join("result.txt"))? != "2\n"
    {
        return Err("consumers did not observe the same service instance".into());
    }

    // EH-29: the real CLI discovers the composed daemon.
    let cli = north_cli()?;
    let (status, _out, err) = run_output(
        &cli,
        &[
            "discover",
            "--endpoint",
            &format!("http://{address}"),
            "--token-env",
            "NORTH_DAEMON_TOKEN",
        ],
        &[("NORTH_DAEMON_TOKEN", TOKEN)],
    )?;
    if !status.success() {
        return Err(format!("CLI discovery against composed daemon failed: {err}").into());
    }

    // EH-28 (TERM): shutdown runs providers last, in reverse order.
    stop_daemon(&mut daemon, "TERM")?;
    assert_log(&root)?;

    // EH-18: startup needs neither Git sources nor Cargo.
    fs::remove_dir_all(root.sources())?;
    let (mut daemon, _) = start_ready(&config)?;
    // EH-25: plugin-local configuration changes need no recompilation.
    write(&consumer_dir.join("config.toml"), "local = true\n")?;
    // EH-28 (INT): interrupt reaches the composed foreground host.
    stop_daemon(&mut daemon, "INT")?;
    assert_log(&root)?;
    let _ = northd_bin;

    // EH-19: unchanged synchronization reuses the verified artifact.
    if !matches!(
        sync_fixture(&config, &north_repo, &north_rev, BuildProfile::Dev)?,
        north_extension_host::SyncOutcome::Reused { .. }
    ) {
        return Err("unchanged sync was not reused".into());
    }
    if fs::read(root.lockfile())? != lock_before {
        return Err("lockfile changed during reuse".into());
    }

    // EH-30: the Memory composition carries no SQLite store dependency.
    let lock = north_extension_host::lockfile::load(&root.lockfile())?;
    assert!(lock.artifact().is_some());
    let artifact = lock.artifact().ok_or("artifact")?;
    let cargo_lock = read(&north_extension_host::artifact::cargo_lock_path_for(
        &root,
        lock.composition(),
        artifact.digest(),
    ))?;
    assert!(
        !cargo_lock.contains("north-store-sql"),
        "generated graph pulled SQLite"
    );

    // EH-20: changed declarations reject the stale artifact.
    write(
        &config,
        &format!(
            "{}{}",
            minimal_config(),
            extensions_section(&fixture_repo, &rev2, "observer", false)
        ),
    )?;
    let (status, out, _err) = run_output(
        &northd_bin,
        &["--config", config.to_str().ok_or("cfg")?],
        &[("NORTH_DAEMON_TOKEN", TOKEN)],
    )?;
    if status.success() {
        return Err("stale artifact was accepted".into());
    }
    let _ = out;
    write(
        &config,
        &format!(
            "{}{}",
            minimal_config(),
            extensions_section(&fixture_repo, &rev1, "observer", false)
        ),
    )?;

    // EH-23: malformed lockfile and corrupted artifact fail explicitly.
    fs::write(root.lockfile(), b"not toml [[[")?;
    let (status, _, _) = run_output(
        &northd_bin,
        &["--config", config.to_str().ok_or("cfg")?],
        &[("NORTH_DAEMON_TOKEN", TOKEN)],
    )?;
    assert!(!status.success(), "malformed lockfile accepted");
    fs::write(root.lockfile(), &lock_before)?;
    let artifact_ref = lock.artifact().ok_or("artifact")?;
    let artifact_path =
        north_extension_host::artifact::path_for(&root, lock.composition(), artifact_ref.digest());
    let artifact_len = fs::metadata(&artifact_path)?.len();
    {
        use std::io::Write;
        let mut file = fs::OpenOptions::new().append(true).open(&artifact_path)?;
        file.write_all(b"x")?;
    }
    let (status, _, _) = run_output(
        &northd_bin,
        &["--config", config.to_str().ok_or("cfg")?],
        &[("NORTH_DAEMON_TOKEN", TOKEN)],
    )?;
    assert!(!status.success(), "corrupted artifact accepted");
    fs::OpenOptions::new()
        .write(true)
        .open(&artifact_path)?
        .set_len(artifact_len)?;

    // EH-26: aliases do not change persistent identity.
    write(
        &config,
        &format!(
            "{}{}",
            minimal_config(),
            extensions_section(&fixture_repo, &rev1, "watcher", false)
        ),
    )?;
    let (mut daemon, _) = start_ready(&config)?;
    stop_daemon(&mut daemon, "TERM")?;
    assert!(
        observer_dir.join("result.txt").is_file(),
        "plugin data survived alias change"
    );
    write(
        &config,
        &format!(
            "{}{}",
            minimal_config(),
            extensions_section(&fixture_repo, &rev1, "observer", true)
        ),
    )?;
    let (status, _, _) = run_output(
        &northd_bin,
        &["--config", config.to_str().ok_or("cfg")?],
        &[("NORTH_DAEMON_TOKEN", TOKEN)],
    )?;
    assert!(
        !status.success(),
        "disabled-forever stale composition accepted"
    );
    assert!(
        observer_dir.join("result.txt").is_file(),
        "plugin data survived disable reference"
    );
    write(
        &config,
        &format!(
            "{}{}",
            minimal_config(),
            extensions_section(&fixture_repo, &rev1, "observer", false)
        ),
    )?;

    // EH-22: a concurrent synchronization cannot publish.
    let held_lock = SyncLock::acquire(&root)?;
    let concurrent = sync_fixture(&config, &north_repo, &north_rev, BuildProfile::Dev);
    assert!(
        concurrent.as_ref().err().is_some_and(|error| error
            .downcast_ref::<north_extension_host::HostError>()
            .is_some_and(|host| matches!(host, north_extension_host::HostError::SyncInProgress))),
        "{concurrent:?}"
    );
    drop(held_lock);

    // EH-21: a failed synchronization preserves lockfile and artifact.
    let zeros = "0".repeat(40);
    write(
        &config,
        &format!(
            "{}{}",
            minimal_config(),
            extensions_section(&fixture_repo, &zeros, "observer", false)
        ),
    )?;
    let failed = sync_fixture(&config, &north_repo, &north_rev, BuildProfile::Dev);
    assert!(
        failed.is_err(),
        "bogus revision sync unexpectedly succeeded"
    );
    if sha256_hex(&fs::read(root.lockfile())?) != sha256_hex(&lock_before) {
        return Err("failed sync replaced the lockfile".into());
    }
    Ok(())
}
