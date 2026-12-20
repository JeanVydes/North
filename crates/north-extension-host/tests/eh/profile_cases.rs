//! EH-A08: build identity is profile-sensitive and reusable when unchanged.

use super::support::{
    R, extensions_section, minimal_config, prepare_fixture_repo, private_tempdir, sync_fixture,
    write,
};
use north_extension_host::build::BuildProfile;
use north_extension_host::layout::InstanceRoot;

#[test]
fn profile_identity_prevents_cross_profile_reuse() -> R {
    let _heavy = super::support::heavy_guard();
    let (_tmp, dir) = private_tempdir()?;
    let (fixture_repo, rev1, _rev2, north_repo, north_rev) = prepare_fixture_repo(&dir)?;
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

    let dev = sync_fixture(&config, &north_repo, &north_rev, BuildProfile::Dev)?;
    assert!(matches!(
        dev,
        north_extension_host::SyncOutcome::Built { .. }
    ));
    let dev_lock = north_extension_host::lockfile::load(&root.lockfile())?;
    assert_eq!(dev_lock.profile(), "dev");
    let dev_composition = dev_lock.composition().clone();
    let dev_artifact = dev_lock.artifact().ok_or("artifact")?.digest().clone();

    let reused = sync_fixture(&config, &north_repo, &north_rev, BuildProfile::Dev)?;
    assert!(matches!(
        reused,
        north_extension_host::SyncOutcome::Reused { .. }
    ));

    // A release synchronization must not reuse the dev artifact.
    let release = sync_fixture(&config, &north_repo, &north_rev, BuildProfile::Release)?;
    assert!(matches!(
        release,
        north_extension_host::SyncOutcome::Built { .. }
    ));
    let release_lock = north_extension_host::lockfile::load(&root.lockfile())?;
    assert_eq!(release_lock.profile(), "release");
    assert_ne!(release_lock.composition(), &dev_composition);
    let release_artifact = release_lock.artifact().ok_or("artifact")?.digest().clone();

    let release_reused = sync_fixture(&config, &north_repo, &north_rev, BuildProfile::Release)?;
    assert!(matches!(
        release_reused,
        north_extension_host::SyncOutcome::Reused { .. }
    ));

    // Switching back reuses the preserved dev artifact bytes rather than a
    // different composition; the previous artifact was never collected.
    sync_fixture(&config, &north_repo, &north_rev, BuildProfile::Dev)?;
    let restored = north_extension_host::lockfile::load(&root.lockfile())?;
    assert_eq!(restored.composition(), &dev_composition);
    assert_eq!(
        restored.artifact().ok_or("artifact")?.digest(),
        &dev_artifact
    );
    assert_ne!(dev_artifact, release_artifact);
    Ok(())
}
