//! EH-A05 and EH-A07: immutable publication and direct composed validation.

use super::process::{northd, run_output, start_ready, stop_daemon};
use super::support::{
    R, extensions_section, minimal_config, prepare_fixture_repo, private_tempdir, read,
    sync_fixture, write,
};
use north_extension_host::build::BuildProfile;
use north_extension_host::layout::InstanceRoot;
use std::fs;
use std::path::Path;

const TOKEN: &str = "north-fixture-only-control-secret-00001";

struct Fixture {
    #[allow(dead_code, reason = "owns the temporary directory for the test")]
    tmp: tempfile::TempDir,
    dir: std::path::PathBuf,
    config: std::path::PathBuf,
    repo: std::path::PathBuf,
    rev1: String,
    rev2: String,
    north_repo: std::path::PathBuf,
    north_rev: String,
}

fn setup() -> R<Fixture> {
    let (tmp, dir) = private_tempdir()?;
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
    Ok(Fixture {
        tmp,
        dir,
        config,
        repo: fixture_repo,
        rev1,
        rev2,
        north_repo,
        north_rev,
    })
}

fn start_run_stop(config: &Path) -> R {
    let (mut daemon, _) = start_ready(config)?;
    stop_daemon(&mut daemon, "TERM")?;
    Ok(())
}

#[test]
fn eha07_obsolete_composed_host_is_rejected_and_data_preserved() -> R {
    let _heavy = super::support::heavy_guard();
    let fixture = setup()?;
    let root = InstanceRoot::for_config(&fixture.config)?;
    let first = sync_fixture(
        &fixture.config,
        &fixture.north_repo,
        &fixture.north_rev,
        BuildProfile::Dev,
    )?;
    let north_extension_host::SyncOutcome::Built {
        artifact,
        composition: original_composition,
    } = first
    else {
        return Err("first sync must build".into());
    };
    start_run_stop(&fixture.config)?;

    let observer_dir =
        root.extension_dir(&north_extension_api::ExtensionId::new("example.observer")?);
    let consumer_dir =
        root.extension_dir(&north_extension_api::ExtensionId::new("example.consumer")?);
    write(&observer_dir.join("persist.txt"), "kept\n")?;

    // Disable the observer and resynchronize: a new composition is built.
    write(
        &fixture.config,
        &format!(
            "{}{}",
            minimal_config(),
            extensions_section(&fixture.repo, &fixture.rev1, "observer", true)
        ),
    )?;
    let disabled = sync_fixture(
        &fixture.config,
        &fixture.north_repo,
        &fixture.north_rev,
        BuildProfile::Dev,
    )?;
    if matches!(disabled, north_extension_host::SyncOutcome::Reused { .. }) {
        return Err("disable must change the composition".into());
    }

    // The old composed binary validates declarations before initializing.
    fs::remove_file(consumer_dir.join("result.txt"))?;
    let (status, _, _) = run_output(
        &artifact,
        &["--config", fixture.config.to_str().ok_or("cfg")?],
        &[("NORTH_DAEMON_TOKEN", TOKEN)],
    )?;
    assert!(!status.success(), "obsolete composed host must reject");
    assert!(
        !consumer_dir.join("result.txt").exists(),
        "no extension may initialize before validation"
    );

    // The new host runs without the disabled extension.
    fs::remove_file(observer_dir.join("result.txt"))?;
    start_run_stop(&fixture.config)?;
    assert!(consumer_dir.join("result.txt").exists());
    assert!(
        !observer_dir.join("result.txt").exists(),
        "disabled extension initialized"
    );

    // Re-enable: the original artifact is still valid and data persisted.
    write(
        &fixture.config,
        &format!(
            "{}{}",
            minimal_config(),
            extensions_section(&fixture.repo, &fixture.rev1, "observer", false)
        ),
    )?;
    sync_fixture(
        &fixture.config,
        &fixture.north_repo,
        &fixture.north_rev,
        BuildProfile::Dev,
    )?;
    let reenabled = north_extension_host::lockfile::load(&root.lockfile())?;
    assert_eq!(
        reenabled.composition(),
        &original_composition,
        "re-enable must reproduce the original composition"
    );
    start_run_stop(&fixture.config)?;
    assert!(
        observer_dir.join("result.txt").exists(),
        "observer did not run again"
    );
    assert_eq!(read(&observer_dir.join("persist.txt"))?, "kept\n");
    let _ = fixture.dir;
    Ok(())
}

#[test]
fn eha05_failed_publication_preserves_previous_lock_and_artifact() -> R {
    let _heavy = super::support::heavy_guard();
    let fixture = setup()?;
    let root = InstanceRoot::for_config(&fixture.config)?;
    sync_fixture(
        &fixture.config,
        &fixture.north_repo,
        &fixture.north_rev,
        BuildProfile::Dev,
    )?;
    let previous_lock = read(&root.lockfile())?;
    let previous = north_extension_host::lockfile::load(&root.lockfile())?;
    let previous_artifact = previous.artifact().ok_or("artifact")?.clone();
    let previous_path = north_extension_host::artifact::path_for(
        &root,
        previous.composition(),
        previous_artifact.digest(),
    );
    north_extension_host::artifact::verify(&previous_path, previous_artifact.digest())?;

    // A second valid extension revision produces a second composition with
    // the same North revision, so the generated host still compiles.
    write(
        &fixture.config,
        &format!(
            "{}{}",
            minimal_config(),
            extensions_section(&fixture.repo, &fixture.rev2, "observer", false)
        ),
    )?;
    sync_fixture(
        &fixture.config,
        &fixture.north_repo,
        &fixture.north_rev,
        BuildProfile::Dev,
    )?;
    let second = north_extension_host::lockfile::load(&root.lockfile())?;
    let second_artifact = second.artifact().ok_or("artifact")?.clone();
    let second_path = north_extension_host::artifact::path_for(
        &root,
        second.composition(),
        second_artifact.digest(),
    );
    north_extension_host::artifact::verify(&second_path, second_artifact.digest())?;

    // Restore the previous committed lock and corrupt the second artifact:
    // the next synchronization compiles, then fails at publication.
    fs::write(root.lockfile(), &previous_lock)?;
    {
        use std::io::Write;
        fs::OpenOptions::new()
            .append(true)
            .open(&second_path)?
            .write_all(b"x")?;
    }
    let failed = sync_fixture(
        &fixture.config,
        &fixture.north_repo,
        &fixture.north_rev,
        BuildProfile::Dev,
    );
    assert!(
        failed.is_err(),
        "corrupted content address must fail publication"
    );
    assert_eq!(
        read(&root.lockfile())?,
        previous_lock,
        "failed sync replaced the lock"
    );
    north_extension_host::artifact::verify(&previous_path, previous_artifact.digest())?;

    // The previously composed daemon still starts with its valid lock and
    // its previous configuration.
    write(
        &fixture.config,
        &format!(
            "{}{}",
            minimal_config(),
            extensions_section(&fixture.repo, &fixture.rev1, "observer", false)
        ),
    )?;
    start_run_stop(&fixture.config)?;
    let _ = northd()?;
    Ok(())
}
