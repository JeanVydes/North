//! Extension administration: synchronization, listing and graph reporting.

use crate::error::{ConfigError, HostError, ManifestError};
use crate::graph::validate_and_order;
use crate::identity::{ResolvedExtension, composition_id, validated_features};
use crate::layout::{InstanceRoot, sha256_hex};
use crate::lockfile::{
    self, CompositionDigest, LockedArtifact, LockedExtension, LockedRequirement, LockedService,
    ManifestDigest,
};
use crate::locking::SyncLock;
use crate::source::{GitRevision, RepositoryUrl, ResolvedGitOrigin};
use north_extension_api::{ExtensionId, ExtensionManifest, extension_api_version};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Default canonical North repository for composed hosts.
pub const CANONICAL_NORTH_SOURCE: &str = "https://github.com/JeanVydes/North";

/// Options shared by one synchronization.
#[derive(Clone, Debug)]
pub struct SyncOptions {
    /// Explicit North revision; falls back to the locked revision.
    pub north_revision: Option<GitRevision>,
    /// North source URL recorded in the lockfile.
    pub north_source: RepositoryUrl,
    /// Requested daemon features, currently only `stock-sqlite`.
    pub features: Vec<String>,
    /// Cargo profile for the generated artifact.
    pub profile: crate::build::BuildProfile,
    /// Host-owned service declarations (identity and version).
    pub reserved_services: std::collections::BTreeSet<crate::host_services::HostServiceDeclaration>,
}

impl SyncOptions {
    /// Options with the canonical North source and a release profile.
    #[must_use]
    pub fn new(north_source: RepositoryUrl) -> Self {
        Self {
            north_revision: None,
            north_source,
            features: Vec::new(),
            profile: crate::build::BuildProfile::Release,
            reserved_services: std::collections::BTreeSet::new(),
        }
    }
}

/// Result of one synchronization.
#[derive(Clone, Debug)]
pub enum SyncOutcome {
    /// No extension is enabled; nothing was compiled.
    NoExtensions,
    /// The locked artifact already matched the active declarations.
    Reused {
        /// Composition identity digest.
        composition: CompositionDigest,
    },
    /// A new artifact was built and locked.
    Built {
        /// Composition identity digest.
        composition: CompositionDigest,
        /// Published artifact path.
        artifact: PathBuf,
    },
}

/// Synchronizes enabled Git extensions into one verified composed artifact.
///
/// # Errors
/// Returns a typed host error when synchronization cannot complete; the previous artifact and lockfile are preserved.
pub fn sync(config_path: &Path, options: &SyncOptions) -> Result<SyncOutcome, HostError> {
    let features = validated_features(&options.features)?;
    let root = InstanceRoot::for_config(config_path)?;
    root.ensure_layout()?;
    let _sync_lock = SyncLock::acquire(&root)?;
    let config = crate::config::load(config_path)?;
    for declaration in config.enabled() {
        if declaration.git().is_none() {
            return Err(HostError::Config(ConfigError::UnsupportedSource));
        }
    }
    if !config.any_enabled() {
        return Ok(SyncOutcome::NoExtensions);
    }
    let resolved = resolve_enabled(&root, &config)?;
    let manifests: Vec<ExtensionManifest> = resolved.iter().map(|r| r.manifest.clone()).collect();
    for manifest in &manifests {
        if let Some(reserved) = manifest.provides().keys().find(|id| {
            options
                .reserved_services
                .iter()
                .any(|declaration| declaration.id() == *id)
        }) {
            return Err(HostError::Graph(crate::error::GraphError::ReservedService(
                reserved.clone(),
            )));
        }
    }
    let order = validate_and_order(&manifests, &options.reserved_services)?;
    let by_id: BTreeMap<ExtensionId, ResolvedExtension> = resolved
        .into_iter()
        .map(|r| (r.manifest.id().clone(), r))
        .collect();

    let existing = lockfile::load_optional(&root.lockfile())?;
    let north_revision = selected_north_revision(existing.as_ref(), options)?;
    let ordered: Vec<&ResolvedExtension> = order.iter().filter_map(|id| by_id.get(id)).collect();
    let declaration_digest = lockfile::declaration_digest(&config);
    let compiler = crate::build::compiler_identity()?;
    let target = format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS);
    let composition = composition_id(
        options.north_source.as_str(),
        &north_revision,
        &features,
        &target,
        &compiler,
        options.profile.cargo_arg(),
        &ordered,
    );
    if is_reusable(&root, existing.as_ref(), &composition) {
        return Ok(SyncOutcome::Reused { composition });
    }

    let staging = root.staging().join(composition.as_str());
    if staging.exists() {
        std::fs::remove_dir_all(&staging).map_err(|_| HostError::Io)?;
    }
    let generated: Vec<crate::build::GeneratedExtension> = ordered
        .iter()
        .map(|item| crate::build::GeneratedExtension {
            manifest: item.manifest.clone(),
            origin: item.origin.clone(),
            manifest_digest: item.manifest_digest.clone(),
        })
        .collect();
    let project = crate::build::generate(
        &staging,
        options.north_source.as_str(),
        north_revision.as_str(),
        &features,
        &generated,
        composition.as_str(),
    )?;
    let executable = crate::build::build_project(&project, options.profile)?;
    let published = crate::artifact::publish(
        &root,
        &executable,
        &project.join("Cargo.lock"),
        &composition,
    )?;
    let locked = locked_records(&ordered);
    let lock = lockfile::ExtensionLock::new(
        options.north_source.clone(),
        north_revision,
        extension_api_version(),
        composition.clone(),
        declaration_digest,
        features,
        options.profile.cargo_arg().to_owned(),
        Some(LockedArtifact::new(
            published.digest.clone(),
            published.cargo_lock_digest.clone(),
            target,
            compiler,
        )),
        locked,
    );
    lockfile::store(&root.lockfile(), &lock)?;
    let _ = std::fs::remove_dir_all(&staging);
    Ok(SyncOutcome::Built {
        composition,
        artifact: published.path,
    })
}

fn is_reusable(
    root: &InstanceRoot,
    existing: Option<&lockfile::ExtensionLock>,
    composition: &CompositionDigest,
) -> bool {
    let Some(lock) = existing else {
        return false;
    };
    if lock.composition() != composition {
        return false;
    }
    let Some(artifact) = lock.artifact() else {
        return false;
    };
    crate::artifact::verify(
        &crate::artifact::path_for(root, lock.composition(), artifact.digest()),
        artifact.digest(),
    )
    .is_ok()
        && crate::artifact::verify_cargo_lock(
            root,
            lock.composition(),
            artifact.digest(),
            artifact.cargo_lock_digest(),
        )
        .is_ok()
}

fn selected_north_revision(
    existing: Option<&lockfile::ExtensionLock>,
    options: &SyncOptions,
) -> Result<GitRevision, HostError> {
    match &options.north_revision {
        Some(revision) => Ok(revision.clone()),
        None => existing
            .map(|lock| lock.north_revision().clone())
            .ok_or(HostError::Config(ConfigError::MissingNorthRevision)),
    }
}

fn resolve_enabled(
    root: &InstanceRoot,
    config: &crate::config::ExtensionsConfig,
) -> Result<Vec<ResolvedExtension>, HostError> {
    let mut resolved: Vec<ResolvedExtension> = Vec::new();
    for declaration in config.enabled() {
        let git = declaration
            .git()
            .ok_or(HostError::Config(ConfigError::UnsupportedSource))?;
        let origin = ResolvedGitOrigin::new(
            git.repository().clone(),
            git.revision().clone(),
            git.package().clone(),
        );
        let cache_dir = root.sources().join(origin.cache_key());
        let package = crate::source::resolve_package(&origin, &cache_dir)?;
        // These are the exact committed blob bytes verified at the requested
        // revision; the working tree is never consulted again.
        let manifest_bytes = package.extension_manifest;
        let manifest = crate::manifest::parse(&manifest_bytes)?;
        if *manifest.identity().version() != package.version {
            return Err(HostError::Manifest(ManifestError::VersionMismatch));
        }
        resolved.push(ResolvedExtension {
            alias: declaration.alias().clone(),
            origin,
            manifest,
            manifest_digest: ManifestDigest::from_digest_hex(sha256_hex(&manifest_bytes)),
        });
    }
    Ok(resolved)
}

fn locked_records(ordered: &[&ResolvedExtension]) -> Vec<LockedExtension> {
    ordered
        .iter()
        .map(|item| {
            let provides: Vec<LockedService> = item
                .manifest
                .provides()
                .iter()
                .map(|(id, provided)| LockedService::new(id.clone(), provided.version().clone()))
                .collect();
            let requires: Vec<LockedRequirement> = item
                .manifest
                .requires()
                .iter()
                .map(|(id, required)| {
                    LockedRequirement::new(
                        id.clone(),
                        required.version_requirement().to_string(),
                        required.cardinality(),
                    )
                })
                .collect();
            LockedExtension::new(
                item.alias.clone(),
                item.manifest.id().clone(),
                item.manifest.identity().version().clone(),
                item.origin.clone(),
                item.manifest_digest.clone(),
                provides,
                requires,
            )
        })
        .collect()
}
