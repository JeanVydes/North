//! Rejection, rollback and stock-path scenarios.

use super::compose::{sync, write_config, write_config_no_provider};
use super::daemon::spawn;
use super::support::{R, prepare_repository};
use north_extension_host::error::{GraphError, HostError};

fn read(path: &std::path::Path) -> R<String> {
    Ok(std::fs::read_to_string(path)?)
}

#[tokio::test]
async fn reserved_identity_is_rejected_before_build() -> R {
    let (_tmp, dir) = super::private_tempdir()?;
    let fixture = prepare_repository(&dir)?;
    let config = dir.join("north.toml");
    write_config(
        &config,
        &fixture.repo,
        &fixture.rev,
        "127.0.0.1:1".parse()?,
        &[("reserved", "example-reserved")],
        &[],
    )?;
    let error = sync(&config, &fixture.north);
    let reserved = error.as_ref().err().is_some_and(|error| {
        error
            .downcast_ref::<HostError>()
            .is_some_and(|host| matches!(host, HostError::Graph(GraphError::ReservedService(_))))
    });
    assert!(reserved, "{error:?}");
    Ok(())
}

#[tokio::test]
async fn initialization_failure_rolls_back_started_extensions() -> R {
    let (_tmp, dir) = super::private_tempdir()?;
    let fixture = prepare_repository(&dir)?;
    let config = dir.join("north.toml");
    write_config(
        &config,
        &fixture.repo,
        &fixture.rev,
        "127.0.0.1:1".parse()?,
        &[
            ("probe", "example-inference-probe"),
            ("boom", "example-boom"),
        ],
        &[("example.inference-probe", &["primary"])],
    )?;
    let root = super::compose::root(&config)?;
    sync(&config, &fixture.north)?;
    let composed = super::artifact(&root)?;
    let mut daemon = spawn(&composed, &config)?;
    let status = daemon.wait_failed()?;
    assert!(!status.success(), "a failed composition must not run");
    let probe_dir = super::plugin(&root, "example.inference-probe")?;
    assert!(
        probe_dir.join("probe-shutdown.txt").is_file(),
        "the previously initialized probe must be shut down"
    );
    let boom_dir = super::plugin(&root, "example.boom")?;
    assert_eq!(read(&boom_dir.join("saw-marker.txt"))?.trim(), "7");
    Ok(())
}

#[tokio::test]
async fn stock_daemon_runs_without_extensions() -> R {
    let (_tmp, dir) = super::private_tempdir()?;
    let config = dir.join("stock.toml");
    std::fs::write(
        &config,
        "[daemon]\nlisten = \"127.0.0.1:0\"\nprincipal = \"test-owner\"\nscope = \"test\"\n[supervisor]\nparallelism = 1\nrecovery_bound = 8\n",
    )?;
    let mut daemon = spawn(&super::daemon::northd()?, &config)?;
    daemon.wait_ready()?;
    assert!(daemon.terminate()?.success());
    Ok(())
}

#[tokio::test]
async fn empty_catalog_starts_without_providers() -> R {
    let (_tmp, dir) = super::private_tempdir()?;
    let fixture = prepare_repository(&dir)?;
    let config = dir.join("north.toml");
    write_config_no_provider(
        &config,
        &fixture.repo,
        &fixture.rev,
        &[("catalog", "example-catalog-empty")],
    )?;
    let root = super::compose::root(&config)?;
    sync(&config, &fixture.north)?;
    let lock = north_extension_host::lockfile::load(&root.lockfile())?;
    let published = lock.artifact().ok_or("artifact")?;
    let artifact =
        north_extension_host::artifact::path_for(&root, lock.composition(), published.digest());
    let mut daemon = spawn(&artifact, &config)?;
    daemon.wait_ready()?;
    assert!(daemon.terminate()?.success());
    let result = read(
        &root
            .extension_dir(&north_extension_api::ExtensionId::new(
                "example.catalog-empty",
            )?)
            .join("result.txt"),
    )?;
    assert!(result.contains("empty=true"), "{result}");
    assert!(result.contains("BindingUnavailable"), "{result}");
    assert!(result.contains("default=false"), "{result}");
    Ok(())
}
