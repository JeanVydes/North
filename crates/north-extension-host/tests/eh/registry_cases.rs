//! EH-10..EH-16: real host registry lifecycle acceptance.

use super::registry_extras::{
    failing_factory, greedy_factory, mismatch_factory, multi_factory, rogue_factory, silent_factory,
};
use super::registry_types::{alpha_factory, consumer_factory, observer_factory, zeta_factory};
use super::support::{R, private_tempdir, read, write};
use north_extension_api::{
    ApiCompatibility, Cardinality, Extension, ExtensionId, ExtensionIdentity, ExtensionManifest,
    ExtensionName, ProvidedService, RequiredService, ServiceId,
};
use north_extension_host::layout::InstanceRoot;
use north_extension_host::registry::Registration;
use semver::{Version, VersionReq};
use std::collections::BTreeMap;
use std::str::FromStr;

fn manifest(
    id: &str,
    provides: &[(&str, &str)],
    requires: &[(&str, &str, Cardinality)],
) -> R<ExtensionManifest> {
    let mut provided_map = BTreeMap::new();
    for (service, version) in provides {
        provided_map.insert(
            ServiceId::from_str(service)?,
            ProvidedService::new(Version::parse(version)?),
        );
    }
    let mut required_map = BTreeMap::new();
    for (service, version, cardinality) in requires {
        required_map.insert(
            ServiceId::from_str(service)?,
            RequiredService::new(VersionReq::parse(version)?, *cardinality),
        );
    }
    Ok(ExtensionManifest::new(
        ExtensionIdentity::new(
            ExtensionId::from_str(id)?,
            ExtensionName::from_str("Test")?,
            Version::new(0, 1, 0),
            None,
            None,
            None,
        ),
        ApiCompatibility::new(Version::new(0, 1, 0)),
        provided_map,
        required_map,
    ))
}

fn provider_manifest(id: &str) -> R<ExtensionManifest> {
    manifest(id, &[("test.service", "0.1.0")], &[])
}

fn registration(manifest: ExtensionManifest, factory: fn() -> Box<dyn Extension>) -> Registration {
    Registration::new(manifest, None, String::new(), factory)
}

fn root_for(dir: &std::path::Path) -> R<InstanceRoot> {
    let root = InstanceRoot::for_config(&dir.join("north.toml"))?;
    root.ensure_layout()?;
    Ok(root)
}

#[tokio::test]
async fn eh11_eh16_same_instance_order_and_reverse_shutdown() -> R {
    let (_tmp, dir) = private_tempdir()?;
    write(&dir.join("north.toml"), super::support::minimal_config())?;
    let root = root_for(&dir)?;
    let registrations = vec![
        registration(provider_manifest("test.alpha")?, alpha_factory),
        registration(
            manifest(
                "test.consumer",
                &[],
                &[("test.service", "0.1.0", Cardinality::ExactlyOne)],
            )?,
            consumer_factory,
        ),
        registration(
            manifest(
                "test.observer",
                &[],
                &[("test.service", "0.1.0", Cardinality::ZeroOrOne)],
            )?,
            observer_factory,
        ),
    ];
    let running = north_extension_host::initialize_all(registrations, &root).await?;
    assert_eq!(
        read(
            &root
                .extension_dir(&ExtensionId::from_str("test.consumer")?)
                .join("result.txt")
        )?,
        "3\n"
    );
    assert_eq!(
        read(
            &root
                .extension_dir(&ExtensionId::from_str("test.observer")?)
                .join("result.txt")
        )?,
        "3\n"
    );
    running.shutdown().await?;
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
            "observer:init",
            "observer:shutdown",
            "consumer:shutdown",
            "alpha:shutdown"
        ]
    );
    Ok(())
}

#[tokio::test]
async fn eh10_multi_provider_order_is_deterministic() -> R {
    let (_tmp, dir) = private_tempdir()?;
    write(&dir.join("north.toml"), super::support::minimal_config())?;
    let root = root_for(&dir)?;
    let registrations = vec![
        registration(provider_manifest("test.zeta")?, zeta_factory),
        registration(provider_manifest("test.alpha")?, alpha_factory),
        registration(
            manifest(
                "test.multi",
                &[],
                &[("test.service", "0.1.0", Cardinality::OneOrMore)],
            )?,
            multi_factory,
        ),
    ];
    let running = north_extension_host::initialize_all(registrations, &root).await?;
    assert_eq!(
        read(
            &root
                .extension_dir(&ExtensionId::from_str("test.multi")?)
                .join("labels.txt")
        )?,
        "alpha,zeta\n"
    );
    running.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn eh12_contract_type_mismatch_is_rejected() -> R {
    let (_tmp, dir) = private_tempdir()?;
    write(&dir.join("north.toml"), super::support::minimal_config())?;
    let root = root_for(&dir)?;
    let registrations = vec![
        registration(provider_manifest("test.alpha")?, alpha_factory),
        registration(
            manifest(
                "test.consumer",
                &[],
                &[("test.service", "0.1.0", Cardinality::ExactlyOne)],
            )?,
            mismatch_factory,
        ),
    ];
    let Err(error) = north_extension_host::initialize_all(registrations, &root).await else {
        return Err("mismatch must fail".into());
    };
    assert!(
        error.to_string().contains("contract type mismatch"),
        "{error}"
    );
    Ok(())
}

#[tokio::test]
async fn eh13_undeclared_publication_is_rejected() -> R {
    let (_tmp, dir) = private_tempdir()?;
    write(&dir.join("north.toml"), super::support::minimal_config())?;
    let root = root_for(&dir)?;
    let registrations = vec![registration(
        manifest("test.rogue", &[], &[])?,
        rogue_factory,
    )];
    let Err(error) = north_extension_host::initialize_all(registrations, &root).await else {
        return Err("undeclared publication must fail".into());
    };
    assert!(
        error.to_string().contains("undeclared service publication"),
        "{error}"
    );
    Ok(())
}

#[tokio::test]
async fn eh14_missing_publication_is_rejected() -> R {
    let (_tmp, dir) = private_tempdir()?;
    write(&dir.join("north.toml"), super::support::minimal_config())?;
    let root = root_for(&dir)?;
    let registrations = vec![registration(
        provider_manifest("test.silent")?,
        silent_factory,
    )];
    let Err(error) = north_extension_host::initialize_all(registrations, &root).await else {
        return Err("missing publication must fail".into());
    };
    assert!(
        matches!(
            error,
            north_extension_host::HostError::Composition(
                north_extension_api::CompositionError::MissingPublication(_)
            )
        ),
        "{error:?}"
    );
    Ok(())
}

#[tokio::test]
async fn eh15_initialization_failure_cleans_up_in_order() -> R {
    let (_tmp, dir) = private_tempdir()?;
    write(&dir.join("north.toml"), super::support::minimal_config())?;
    let root = root_for(&dir)?;
    let registrations = vec![
        registration(provider_manifest("test.alpha")?, alpha_factory),
        registration(
            manifest(
                "test.failing",
                &[],
                &[("test.service", "0.1.0", Cardinality::ExactlyOne)],
            )?,
            failing_factory,
        ),
    ];
    let Err(error) = north_extension_host::initialize_all(registrations, &root).await else {
        return Err("failure must abort composition".into());
    };
    assert!(
        matches!(
            &error,
            north_extension_host::HostError::Initialization { extension, .. } if extension.as_str() == "test.failing"
        ),
        "{error:?}"
    );
    assert_eq!(
        read(
            &root
                .extension_dir(&ExtensionId::from_str("test.failing")?)
                .join("shutdown.txt")
        )?,
        "failing\n"
    );
    let log = read(
        &root
            .extension_dir(&ExtensionId::from_str("test.alpha")?)
            .join("calls.log"),
    )?;
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        vec![
            "alpha:init",
            "failing:init",
            "failing:shutdown",
            "alpha:shutdown"
        ]
    );
    Ok(())
}

#[tokio::test]
async fn eh13_undeclared_dependency_is_rejected() -> R {
    let (_tmp, dir) = private_tempdir()?;
    write(&dir.join("north.toml"), super::support::minimal_config())?;
    let root = root_for(&dir)?;
    let registrations = vec![
        registration(provider_manifest("test.alpha")?, alpha_factory),
        registration(manifest("test.greedy", &[], &[])?, greedy_factory),
    ];
    let Err(error) = north_extension_host::initialize_all(registrations, &root).await else {
        return Err("undeclared dependency must fail".into());
    };
    assert!(
        error.to_string().contains("undeclared dependency access"),
        "{error}"
    );
    Ok(())
}
