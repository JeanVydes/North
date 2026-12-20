//! EH-06..EH-09 and EH-24: graph validation and canonical identities.

use super::support::R;
use north_extension_api::{
    ApiCompatibility, Cardinality, ExtensionId, ExtensionIdentity, ExtensionManifest,
    ExtensionName, ProvidedService, RequiredService, ServiceId,
};
use north_extension_host::error::{GraphError, HostError};
use north_extension_host::graph::{
    SourceIdentity, validate_and_order, validate_canonical_identities,
};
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

#[test]
fn eh06_missing_required_service_fails() -> R {
    let consumer = manifest(
        "example.consumer",
        &[],
        &[("example.service", "0.1.0", Cardinality::ExactlyOne)],
    )?;
    let Err(error) = validate_and_order(&[consumer], &std::collections::BTreeSet::new()) else {
        return Err("missing service must fail".into());
    };
    assert!(
        matches!(
            error,
            HostError::Graph(GraphError::MissingDependency { .. })
        ),
        "{error:?}"
    );
    Ok(())
}

#[test]
fn eh08_dependency_cycle_fails() -> R {
    let a = manifest(
        "example.a",
        &[("example.a-service", "0.1.0")],
        &[("example.b-service", "0.1.0", Cardinality::ExactlyOne)],
    )?;
    let b = manifest(
        "example.b",
        &[("example.b-service", "0.1.0")],
        &[("example.a-service", "0.1.0", Cardinality::ExactlyOne)],
    )?;
    let Err(error) = validate_and_order(&[a, b], &std::collections::BTreeSet::new()) else {
        return Err("cycle must fail".into());
    };
    assert!(
        matches!(error, HostError::Graph(GraphError::Cycle(_))),
        "{error:?}"
    );
    Ok(())
}

#[test]
fn eh09_singleton_ambiguity_fails_without_choosing() -> R {
    let one = manifest("example.one", &[("example.service", "0.1.0")], &[])?;
    let two = manifest("example.two", &[("example.service", "0.1.0")], &[])?;
    let consumer = manifest(
        "example.consumer",
        &[],
        &[("example.service", "0.1.0", Cardinality::ExactlyOne)],
    )?;
    let Err(error) = validate_and_order(&[one, two, consumer], &std::collections::BTreeSet::new())
    else {
        return Err("ambiguity must fail".into());
    };
    assert!(
        matches!(error, HostError::Graph(GraphError::AmbiguousService { .. })),
        "{error:?}"
    );
    Ok(())
}

#[test]
fn version_incompatibility_and_self_dependency_fail() -> R {
    let provider = manifest("example.provider", &[("example.service", "0.2.0")], &[])?;
    let consumer = manifest(
        "example.consumer",
        &[],
        &[("example.service", "=0.1.0", Cardinality::ExactlyOne)],
    )?;
    let Err(error) = validate_and_order(&[provider, consumer], &std::collections::BTreeSet::new())
    else {
        return Err("incompatible version must fail".into());
    };
    assert!(
        matches!(
            error,
            HostError::Graph(GraphError::IncompatibleVersion { .. })
        ),
        "{error:?}"
    );

    let selfish = manifest(
        "example.selfish",
        &[("example.service", "0.1.0")],
        &[("example.service", "0.1.0", Cardinality::ZeroOrMore)],
    )?;
    let Err(error) = validate_and_order(&[selfish], &std::collections::BTreeSet::new()) else {
        return Err("self dependency must fail".into());
    };
    assert!(
        matches!(error, HostError::Graph(GraphError::SelfDependency(..))),
        "{error:?}"
    );
    Ok(())
}

#[test]
fn deterministic_topological_order() -> R {
    let provider = manifest("example.provider", &[("example.service", "0.1.0")], &[])?;
    let consumer = manifest(
        "example.consumer",
        &[],
        &[("example.service", "0.1.0", Cardinality::ExactlyOne)],
    )?;
    let observer = manifest(
        "example.observer",
        &[],
        &[("example.service", "0.1.0", Cardinality::ZeroOrOne)],
    )?;
    let order = validate_and_order(
        &[observer, consumer, provider],
        &std::collections::BTreeSet::new(),
    )?;
    let names: Vec<String> = order.iter().map(|id| id.as_str().to_owned()).collect();
    assert_eq!(
        names,
        vec!["example.provider", "example.consumer", "example.observer"]
    );
    Ok(())
}

#[test]
fn eh24_split_canonical_identities_fail() -> R {
    let good = vec![
        SourceIdentity {
            name: "norte".to_owned(),
            version: "0.1.0".to_owned(),
            source: "git+one".to_owned(),
        },
        SourceIdentity {
            name: "unrelated".to_owned(),
            version: "1.0.0".to_owned(),
            source: "registry+a".to_owned(),
        },
        SourceIdentity {
            name: "unrelated".to_owned(),
            version: "1.0.0".to_owned(),
            source: "registry+b".to_owned(),
        },
    ];
    validate_canonical_identities(&good)?;
    let split = vec![
        SourceIdentity {
            name: "norte".to_owned(),
            version: "0.1.0".to_owned(),
            source: "git+one".to_owned(),
        },
        SourceIdentity {
            name: "norte".to_owned(),
            version: "0.1.0".to_owned(),
            source: "git+two".to_owned(),
        },
    ];
    assert!(validate_canonical_identities(&split).is_err());
    // Same source, different versions of a shared contract crate.
    let versions = vec![
        SourceIdentity {
            name: "north-extension-api".to_owned(),
            version: "0.1.0".to_owned(),
            source: "git+same".to_owned(),
        },
        SourceIdentity {
            name: "north-extension-api".to_owned(),
            version: "0.2.0".to_owned(),
            source: "git+same".to_owned(),
        },
    ];
    assert!(validate_canonical_identities(&versions).is_err());
    // Path identity cannot masquerade as the Git contract crate.
    let inference_split = vec![
        SourceIdentity {
            name: "north-inference-api".to_owned(),
            version: "0.1.0".to_owned(),
            source: "git+one".to_owned(),
        },
        SourceIdentity {
            name: "north-inference-api".to_owned(),
            version: "0.1.0".to_owned(),
            source: "git+two".to_owned(),
        },
    ];
    assert!(validate_canonical_identities(&inference_split).is_err());
    let path_mix = vec![
        SourceIdentity {
            name: "icr".to_owned(),
            version: "0.1.0".to_owned(),
            source: "git+canonical".to_owned(),
        },
        SourceIdentity {
            name: "icr".to_owned(),
            version: "0.1.0".to_owned(),
            source: "path+local".to_owned(),
        },
    ];
    assert!(validate_canonical_identities(&path_mix).is_err());
    Ok(())
}

#[test]
fn host_service_versions_are_enforced() -> R {
    use north_extension_host::HostServiceDeclaration;
    let consumer = manifest(
        "example.consumer",
        &[],
        &[("host.service", "=1.0.0", Cardinality::ExactlyOne)],
    )?;
    let declaration = HostServiceDeclaration::from_parts(
        ServiceId::from_str("host.service")?,
        Version::new(1, 0, 0),
    );
    let host = std::collections::BTreeSet::from([declaration.clone()]);
    validate_and_order(std::slice::from_ref(&consumer), &host)?;

    let wrong = HostServiceDeclaration::from_parts(
        ServiceId::from_str("host.service")?,
        Version::new(2, 0, 0),
    );
    let error = validate_and_order(
        std::slice::from_ref(&consumer),
        &std::collections::BTreeSet::from([wrong]),
    );
    assert!(
        matches!(
            error,
            Err(HostError::Graph(GraphError::IncompatibleVersion { .. }))
        ),
        "{error:?}"
    );
    Ok(())
}
