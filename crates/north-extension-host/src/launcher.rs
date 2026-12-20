//! Authoritative active-composition validation shared by launcher and host.

use crate::artifact;
use crate::error::{ArtifactError, ConfigError, HostError};
use crate::layout::InstanceRoot;
use crate::lockfile::{self, CompositionDigest};
use crate::registry::Registration;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// What the stock launcher must do for one configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LauncherDecision {
    /// No extension is enabled; run the stock daemon path.
    Stock,
    /// Replace this process with the verified composed host.
    Composed(PathBuf),
}

/// A validated active composition and its executable.
#[derive(Clone, Debug)]
pub struct ActiveComposition {
    /// Verified composed-host executable path.
    pub artifact: PathBuf,
}

/// Validates active declarations against the locked composition.
///
/// This is the single authoritative check used by both the stock launcher
/// and a directly invoked composed host. `None` means no extension is
/// enabled and the stock path applies.
///
/// # Errors
/// Returns a typed host error when the active composition is stale,
/// missing, unsupported, or fails verification.
pub fn validate_active(config_path: &Path) -> Result<Option<ActiveComposition>, HostError> {
    let config = crate::config::load(config_path)?;
    if !config.any_enabled() {
        return Ok(None);
    }
    for declaration in config.enabled() {
        if declaration.git().is_none() {
            return Err(HostError::Config(ConfigError::UnsupportedSource));
        }
    }
    let root = InstanceRoot::for_config(config_path)?;
    let lock = lockfile::load_optional(&root.lockfile())?
        .ok_or(HostError::Artifact(ArtifactError::Missing))?;
    if lock.launcher_format() != lockfile::LAUNCHER_FORMAT_VERSION {
        return Err(HostError::Artifact(
            ArtifactError::IncompatibleLauncherFormat(lock.launcher_format()),
        ));
    }
    if lock.declaration_digest() != &lockfile::declaration_digest(&config) {
        return Err(HostError::Artifact(ArtifactError::StaleDeclarations));
    }
    let artifact = lock
        .artifact()
        .ok_or(HostError::Artifact(ArtifactError::Missing))?;
    let path = artifact::path_for(&root, lock.composition(), artifact.digest());
    artifact::verify(&path, artifact.digest())?;
    artifact::verify_cargo_lock(
        &root,
        lock.composition(),
        artifact.digest(),
        artifact.cargo_lock_digest(),
    )?;
    Ok(Some(ActiveComposition { artifact: path }))
}

/// Verifies enabled declarations against the locked, built composition.
///
/// # Errors
/// Returns a typed host error when the active composition is stale, missing, or fails verification.
pub fn artifact_for(config_path: &Path) -> Result<LauncherDecision, HostError> {
    match validate_active(config_path)? {
        None => Ok(LauncherDecision::Stock),
        Some(active) => Ok(LauncherDecision::Composed(active.artifact)),
    }
}

/// Validates a directly invoked composed host against active declarations.
///
/// No extension factory may run before this succeeds.
///
/// # Errors
/// Returns a typed host error when declarations, lockfile, embedded
/// registrations, or artifact identity do not agree.
pub fn validate_active_composed(
    config_path: &Path,
    composition: &str,
    registrations: &[Registration],
) -> Result<(), HostError> {
    let root = InstanceRoot::for_config(config_path)?;
    let lock = lockfile::load_optional(&root.lockfile())?
        .ok_or(HostError::Artifact(ArtifactError::Missing))?;
    let expected = CompositionDigest::parse_hex(composition.to_owned())
        .map_err(|_| HostError::Artifact(ArtifactError::CompositionMismatch))?;
    if lock.composition() != &expected {
        return Err(HostError::Artifact(ArtifactError::CompositionMismatch));
    }
    if validate_active(config_path)?.is_none() {
        return Err(HostError::Artifact(ArtifactError::StaleDeclarations));
    }
    verify_embedded(registrations, &lock)
}

/// Verifies embedded registrations against the locked composition.
///
/// # Errors
/// Returns a typed host error when the embedded composition differs from the lockfile.
pub fn verify_embedded(
    registrations: &[Registration],
    lock: &lockfile::ExtensionLock,
) -> Result<(), HostError> {
    let locked: BTreeSet<CompositionKey> = lock
        .extensions()
        .iter()
        .map(|extension| CompositionKey {
            identity: extension.identity().as_str().to_owned(),
            package: extension.origin().package().as_str().to_owned(),
            repository: extension.origin().repository().as_str().to_owned(),
            revision: extension.origin().revision().as_str().to_owned(),
            manifest_digest: extension.manifest_digest().as_str().to_owned(),
        })
        .collect();
    let mut embedded: BTreeSet<CompositionKey> = BTreeSet::new();
    for registration in registrations {
        let origin = registration
            .origin()
            .ok_or(HostError::Artifact(ArtifactError::CompositionMismatch))?;
        embedded.insert(CompositionKey {
            identity: registration.manifest().id().as_str().to_owned(),
            package: origin.package().as_str().to_owned(),
            repository: origin.repository().as_str().to_owned(),
            revision: origin.revision().as_str().to_owned(),
            manifest_digest: registration.manifest_digest().as_str().to_owned(),
        });
    }
    if locked == embedded {
        Ok(())
    } else {
        Err(HostError::Artifact(ArtifactError::CompositionMismatch))
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct CompositionKey {
    identity: String,
    package: String,
    repository: String,
    revision: String,
    manifest_digest: String,
}
