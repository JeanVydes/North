//! Extension administration: synchronization, listing and graph reporting.

use crate::error::{ConfigError, HostError, ManifestError};
use crate::graph::validate_and_order;
use crate::layout::{InstanceRoot, SyncLock, sha256_hex};
use crate::lockfile::{self, LockedArtifact, LockedExtension, LockedRequirement, LockedService};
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
        composition: String,
    },
    /// A new artifact was built and locked.
    Built {
        /// Composition identity digest.
        composition: String,
        /// Published artifact path.
        artifact: PathBuf,
    },
}

#[derive(Clone)]
struct Resolved {
    alias: north_extension_api::ExtensionAlias,
    origin: ResolvedGitOrigin,
    manifest: ExtensionManifest,
    manifest_digest: String,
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
    let order = validate_and_order(&manifests)?;
    let by_id: BTreeMap<ExtensionId, Resolved> = resolved
        .into_iter()
        .map(|r| (r.manifest.id().clone(), r))
        .collect();

    let existing = lockfile::load_optional(&root.lockfile())?;
    let north_revision = match &options.north_revision {
        Some(revision) => revision.clone(),
        None => existing
            .as_ref()
            .map(|lock| lock.north_revision().clone())
            .ok_or(HostError::Config(ConfigError::MissingNorthRevision))?,
    };
    let ordered: Vec<&Resolved> = order.iter().filter_map(|id| by_id.get(id)).collect();
    let declaration_digest = lockfile::declaration_digest(&config);
    let compiler = crate::build::compiler_identity()?;
    let target = format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS);
    let composition = composition_id(
        options.north_source.as_str(),
        &north_revision,
        &features,
        &target,
        &compiler,
        &ordered,
    );
    if let Some(lock) = &existing
        && lock.composition() == composition
        && let Some(artifact) = lock.artifact()
    {
        let path = root.root().join(artifact.path());
        if crate::artifact::verify(&path, artifact.digest()).is_ok() {
            return Ok(SyncOutcome::Reused { composition });
        }
    }

    let staging = root.staging().join(&composition);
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
        &composition,
    )?;
    let executable = crate::build::build_project(&project, options.profile)?;
    let published = crate::artifact::publish(&root, &executable, &composition)?;
    let _ = std::fs::copy(
        project.join("Cargo.lock"),
        root.builds().join(&composition).join("Cargo.lock"),
    );
    let cargo_lock_digest =
        crate::layout::sha256_file(&project.join("Cargo.lock"), 8 * 1024 * 1024)?;
    let locked = locked_records(&ordered);
    let lock = lockfile::ExtensionLock::new(
        options.north_source.as_str().to_owned(),
        north_revision,
        extension_api_version(),
        composition.clone(),
        declaration_digest,
        features,
        Some(LockedArtifact::new(
            published.digest.clone(),
            cargo_lock_digest,
            published.relative_path.clone(),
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

fn resolve_enabled(
    root: &InstanceRoot,
    config: &crate::config::ExtensionsConfig,
) -> Result<Vec<Resolved>, HostError> {
    let mut resolved: Vec<Resolved> = Vec::new();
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
        let manifest_path = package.package_dir.join("extension.toml");
        let manifest_bytes =
            crate::layout::read_bounded(&manifest_path, crate::layout::MANIFEST_LIMIT)
                .map_err(|_| HostError::Manifest(ManifestError::Io))?;
        let manifest = crate::manifest::parse(&manifest_bytes)?;
        if *manifest.identity().version() != package.version {
            return Err(HostError::Manifest(ManifestError::VersionMismatch));
        }
        resolved.push(Resolved {
            alias: declaration.alias().clone(),
            origin,
            manifest,
            manifest_digest: sha256_hex(&manifest_bytes),
        });
    }
    Ok(resolved)
}

fn locked_records(ordered: &[&Resolved]) -> Vec<LockedExtension> {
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

fn validated_features(features: &[String]) -> Result<Vec<String>, HostError> {
    let mut out: Vec<String> = Vec::new();
    for feature in features {
        if feature != "stock-sqlite" {
            return Err(HostError::Config(ConfigError::InvalidDeclaration(
                "unknown daemon feature",
            )));
        }
        if !out.iter().any(|existing| existing == feature) {
            out.push(feature.clone());
        }
    }
    out.sort();
    Ok(out)
}

fn composition_id(
    north_source: &str,
    north_revision: &GitRevision,
    features: &[String],
    target: &str,
    compiler: &str,
    ordered: &[&Resolved],
) -> String {
    use std::fmt::Write as _;
    let mut framed = String::new();
    let _ = writeln!(framed, "north-source\n{north_source}");
    let _ = writeln!(framed, "north-revision\n{north_revision}");
    let _ = writeln!(framed, "extension-api\n{}", extension_api_version());
    let _ = write!(
        framed,
        "launcher-format\n{}\n",
        lockfile::LAUNCHER_FORMAT_VERSION
    );
    let _ = writeln!(framed, "features\n{}", features.join(","));
    let _ = writeln!(framed, "target\n{target}");
    let _ = writeln!(framed, "compiler\n{compiler}");
    for item in ordered {
        let _ = writeln!(
            framed,
            "extension\n{}\n{}\n{}\n{}\n{}\n{}",
            item.manifest.id(),
            item.origin.package(),
            item.origin.repository(),
            item.origin.revision(),
            item.manifest.identity().version(),
            item.manifest_digest,
        );
    }
    sha256_hex(framed.as_bytes())
}
