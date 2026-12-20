//! EH-A01/EH-A02: rollback and retained-registry regressions.

use super::registry_extras::solo_factory;
use super::registry_types::{
    alpha_factory, consumer_factory, manifest, observer_factory, provider_manifest, registration,
    root_for,
};
use super::support::{R, private_tempdir, read, write};
use north_extension_api::{Cardinality, ExtensionId};
use std::str::FromStr;

#[tokio::test]
async fn eha01_directory_failure_rolls_back_previous_provider() -> R {
    let (_tmp, dir) = private_tempdir()?;
    write(&dir.join("north.toml"), super::support::minimal_config())?;
    let root = root_for(&dir)?;
    // Make the consumer directory impossible to prepare: a regular file
    // occupies its canonical plugin path.
    let consumer_dir = root.extension_dir(&ExtensionId::from_str("test.consumer")?);
    write(&consumer_dir, "occupied\n")?;
    let registrations = vec![
        registration(provider_manifest("test.alpha")?, alpha_factory)?,
        registration(
            manifest(
                "test.consumer",
                &[],
                &[("test.service", "0.1.0", Cardinality::ExactlyOne)],
            )?,
            consumer_factory,
        )?,
    ];
    let Err(error) = north_extension_host::initialize_all(
        registrations,
        &root,
        &north_extension_host::NoHostServices,
    )
    .await
    else {
        return Err("directory failure must abort".into());
    };
    assert!(
        matches!(
            &error,
            north_extension_host::HostError::Initialization { extension, .. } if extension.as_str() == "test.consumer"
        ),
        "{error:?}"
    );
    let log = read(
        &root
            .extension_dir(&ExtensionId::from_str("test.alpha")?)
            .join("calls.log"),
    )?;
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        vec!["alpha:init", "alpha:shutdown"]
    );
    Ok(())
}

#[tokio::test]
async fn eha01_multiple_rollbacks_run_in_reverse_order() -> R {
    let (_tmp, dir) = private_tempdir()?;
    write(&dir.join("north.toml"), super::support::minimal_config())?;
    let root = root_for(&dir)?;
    let observer_dir = root.extension_dir(&ExtensionId::from_str("test.observer")?);
    write(&observer_dir, "occupied\n")?;
    let registrations = vec![
        registration(provider_manifest("test.alpha")?, alpha_factory)?,
        registration(
            manifest(
                "test.consumer",
                &[],
                &[("test.service", "0.1.0", Cardinality::ExactlyOne)],
            )?,
            consumer_factory,
        )?,
        registration(
            manifest(
                "test.observer",
                &[],
                &[("test.service", "0.1.0", Cardinality::ZeroOrOne)],
            )?,
            observer_factory,
        )?,
    ];
    let Err(error) = north_extension_host::initialize_all(
        registrations,
        &root,
        &north_extension_host::NoHostServices,
    )
    .await
    else {
        return Err("directory failure must abort".into());
    };
    assert!(error.to_string().contains("test.observer"), "{error}");
    let log = read(
        &root
            .extension_dir(&ExtensionId::from_str("test.alpha")?)
            .join("calls.log"),
    )?;
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        vec![
            "alpha:init",
            "consumer:init",
            "consumer:shutdown",
            "alpha:shutdown"
        ]
    );
    Ok(())
}

#[tokio::test]
async fn eha02_unconsumed_service_lives_until_composition_shutdown() -> R {
    let (_tmp, dir) = private_tempdir()?;
    write(&dir.join("north.toml"), super::support::minimal_config())?;
    let root = root_for(&dir)?;
    let registrations = vec![registration(provider_manifest("test.solo")?, solo_factory)?];
    let running = north_extension_host::initialize_all(
        registrations,
        &root,
        &north_extension_host::NoHostServices,
    )
    .await?;
    let solo_dir = root.extension_dir(&ExtensionId::from_str("test.solo")?);
    assert!(
        !solo_dir.join("dropped.txt").exists(),
        "registry must retain the service"
    );
    running.shutdown().await?;
    assert_eq!(read(&solo_dir.join("alive.txt"))?, "alive\n");
    assert!(
        solo_dir.join("dropped.txt").exists(),
        "service released at termination"
    );
    Ok(())
}

struct FailingHost {
    failing: ExtensionId,
}

impl north_extension_host::HostServiceSource for FailingHost {
    fn provided(&self) -> std::collections::BTreeSet<north_extension_host::HostServiceDeclaration> {
        std::collections::BTreeSet::new()
    }

    fn services_for(
        &self,
        extension: &ExtensionId,
    ) -> Result<north_extension_host::HostServiceSet, north_extension_host::HostError> {
        if extension == &self.failing {
            Err(north_extension_host::HostError::Io)
        } else {
            Ok(north_extension_host::HostServiceSet::new())
        }
    }
}

#[tokio::test]
async fn eha01_host_service_failure_rolls_back_initialized_extensions() -> R {
    let (_tmp, dir) = private_tempdir()?;
    write(&dir.join("north.toml"), super::support::minimal_config())?;
    let root = root_for(&dir)?;
    let observer_id = ExtensionId::from_str("test.observer")?;
    let registrations = vec![
        registration(provider_manifest("test.alpha")?, alpha_factory)?,
        registration(
            manifest(
                "test.consumer",
                &[],
                &[("test.service", "0.1.0", Cardinality::ExactlyOne)],
            )?,
            consumer_factory,
        )?,
        registration(
            manifest(
                "test.observer",
                &[],
                &[("test.service", "0.1.0", Cardinality::ZeroOrOne)],
            )?,
            observer_factory,
        )?,
    ];
    let host = FailingHost {
        failing: observer_id.clone(),
    };
    let Err(error) = north_extension_host::initialize_all(registrations, &root, &host).await else {
        return Err("host service failure must abort composition".into());
    };
    assert!(error.to_string().contains("test.observer"), "{error}");
    let log = read(
        &root
            .extension_dir(&ExtensionId::from_str("test.alpha")?)
            .join("calls.log"),
    )?;
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        vec![
            "alpha:init",
            "consumer:init",
            "consumer:shutdown",
            "alpha:shutdown"
        ]
    );
    Ok(())
}
