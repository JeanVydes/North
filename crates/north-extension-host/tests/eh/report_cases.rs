//! EH-A10: administration reporting separated from synchronized state.

use super::support::{R, minimal_config, private_tempdir, write};
use north_extension_api::{ExtensionAlias, ExtensionId, ServiceId};
use north_extension_host::error::HostError;
use north_extension_host::layout::InstanceRoot;
use north_extension_host::lockfile::{
    CompositionDigest, DeclarationDigest, ExtensionLock, LockedExtension, LockedService,
    ManifestDigest,
};
use north_extension_host::report::ListState;
use north_extension_host::source::{GitRevision, RepositoryUrl, ResolvedGitOrigin};
use semver::Version;
use std::path::Path;
use std::str::FromStr;

const REV_A: &str = "0123456789abcdef0123456789abcdef01234567";
const REV_B: &str = "fedcba9876543210fedcba9876543210fedcba98";

fn config_with(alias: &str, rev: &str, disabled: bool) -> String {
    format!(
        "{minimal}[extensions]\n{alias} = {{ git = \"https://example.invalid/repo\", rev = \"{rev}\", package = \"fixture-pkg\", disabled = {disabled} }}\n",
        minimal = minimal_config()
    )
}

fn store_lock(root: &InstanceRoot, config_path: &Path) -> R {
    let config = north_extension_host::config::load(config_path)?;
    let origin = ResolvedGitOrigin::new(
        RepositoryUrl::new("https://example.invalid/repo")?,
        GitRevision::from_str(REV_A)?,
        north_extension_api::PackageName::from_str("fixture-pkg")?,
    );
    let extension = LockedExtension::new(
        ExtensionAlias::from_str("first-alias")?,
        ExtensionId::from_str("example.fixture")?,
        Version::new(0, 1, 0),
        origin,
        ManifestDigest::parse_hex("0".repeat(64))?,
        vec![LockedService::new(
            ServiceId::from_str("example.service")?,
            Version::new(0, 1, 0),
        )],
        vec![],
    );
    let lock = ExtensionLock::new(
        RepositoryUrl::new("https://github.com/JeanVydes/North")?,
        GitRevision::from_str(REV_A)?,
        north_extension_api::extension_api_version(),
        CompositionDigest::parse_hex("1".repeat(64))?,
        north_extension_host::lockfile::declaration_digest(&config),
        vec![],
        "dev".to_owned(),
        None,
        vec![extension],
    );
    north_extension_host::lockfile::store(&root.lockfile(), &lock)?;
    let _ = DeclarationDigest::parse_hex("2".repeat(64))?;
    Ok(())
}

#[test]
fn alias_change_keeps_identity_by_origin() -> R {
    let (_tmp, dir) = private_tempdir()?;
    let config_path = dir.join("north.toml");
    write(&config_path, &config_with("first-alias", REV_A, false))?;
    let root = InstanceRoot::for_config(&config_path)?;
    root.ensure_layout()?;
    store_lock(&root, &config_path)?;
    let renamed = config_with("second-alias", REV_A, false);
    write(&config_path, &renamed)?;
    let entries = north_extension_host::list(&config_path)?;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].state, ListState::Resolved);
    assert_eq!(
        entries[0]
            .identity
            .as_ref()
            .map(north_extension_api::ExtensionId::as_str),
        Some("example.fixture")
    );
    assert_eq!(entries[0].alias.as_str(), "second-alias");
    Ok(())
}

#[test]
fn changed_source_loses_locked_metadata_and_graph_is_stale() -> R {
    let (_tmp, dir) = private_tempdir()?;
    let config_path = dir.join("north.toml");
    write(&config_path, &config_with("first-alias", REV_A, false))?;
    let root = InstanceRoot::for_config(&config_path)?;
    root.ensure_layout()?;
    store_lock(&root, &config_path)?;
    write(&config_path, &config_with("first-alias", REV_B, false))?;
    let entries = north_extension_host::list(&config_path)?;
    assert_eq!(entries[0].state, ListState::Unresolved);
    assert!(entries[0].identity.is_none());
    let error = north_extension_host::graph(&config_path, &std::collections::BTreeSet::new());
    assert!(
        matches!(
            error,
            Err(HostError::Artifact(
                north_extension_host::error::ArtifactError::StaleDeclarations
            ))
        ),
        "{error:?}"
    );
    // Disabled declarations are not part of the active graph.
    write(&config_path, &config_with("first-alias", REV_B, true))?;
    let entries = north_extension_host::list(&config_path)?;
    assert_eq!(entries[0].state, ListState::Disabled);
    assert_eq!(
        north_extension_host::graph(&config_path, &std::collections::BTreeSet::new())?.len(),
        0
    );
    Ok(())
}

#[test]
fn graph_reports_host_provided_edges_without_a_fake_extension() -> R {
    use north_extension_api::ServiceOrigin;
    let (_tmp, dir) = private_tempdir()?;
    let config_path = dir.join("north.toml");
    let host_service = ServiceId::from_str("north.inference.catalog")?;
    write(
        &config_path,
        &format!(
            "{minimal}[extensions.fixture]\ngit = \"https://example.invalid/repo\"\nrev = \"{REV_A}\"\npackage = \"fixture-pkg\"\n",
            minimal = minimal_config()
        ),
    )?;
    let root = InstanceRoot::for_config(&config_path)?;
    root.ensure_layout()?;
    // Lock a consumer requiring the host service.
    let config = north_extension_host::config::load(&config_path)?;
    let origin = ResolvedGitOrigin::new(
        RepositoryUrl::new("https://example.invalid/repo")?,
        GitRevision::from_str(REV_A)?,
        north_extension_api::PackageName::from_str("fixture-pkg")?,
    );
    let extension = LockedExtension::new(
        ExtensionAlias::from_str("fixture")?,
        ExtensionId::from_str("example.fixture")?,
        Version::new(0, 1, 0),
        origin,
        ManifestDigest::parse_hex("0".repeat(64))?,
        vec![],
        vec![north_extension_host::lockfile::LockedRequirement::new(
            host_service.clone(),
            "=1.0.0".to_owned(),
            north_extension_api::Cardinality::ExactlyOne,
        )],
    );
    let lock = ExtensionLock::new(
        RepositoryUrl::new("https://github.com/JeanVydes/North")?,
        GitRevision::from_str(REV_A)?,
        north_extension_api::extension_api_version(),
        CompositionDigest::parse_hex("1".repeat(64))?,
        north_extension_host::lockfile::declaration_digest(&config),
        vec![],
        "dev".to_owned(),
        None,
        vec![extension],
    );
    north_extension_host::lockfile::store(&root.lockfile(), &lock)?;
    let compatible = north_extension_host::HostServiceDeclaration::from_parts(
        host_service,
        Version::new(1, 0, 0),
    );
    let edges = north_extension_host::graph(
        &config_path,
        &std::collections::BTreeSet::from([compatible]),
    )?;
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0].provider, ServiceOrigin::Host);
    assert_eq!(edges[0].consumer.as_str(), "example.fixture");
    // An incompatible host version is never a resolved dependency.
    let incompatible = north_extension_host::HostServiceDeclaration::from_parts(
        ServiceId::from_str("north.inference.catalog")?,
        Version::new(2, 0, 0),
    );
    assert!(
        north_extension_host::graph(
            &config_path,
            &std::collections::BTreeSet::from([incompatible]),
        )?
        .is_empty()
    );
    Ok(())
}
