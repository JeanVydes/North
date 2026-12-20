//! Trusted compiled-extension composition for the generated host.

use super::{load_instance, serve_loaded, shutdown_signal};
use north_extension_api::{
    ApiCompatibility, Cardinality, Extension, ExtensionDescription, ExtensionId, ExtensionIdentity,
    ExtensionLicense, ExtensionManifest, ExtensionName, PackageName, ProvidedService,
    RequiredService, ServiceId,
};
use north_extension_host::source::{GitRevision, RepositoryUrl};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::ExitCode;
use std::str::FromStr;
use std::time::Duration;

/// Factory offered by every installable extension package.
pub type ExtensionFactory = fn() -> Box<dyn Extension>;

/// One validated extension embedded in the compiled composition.
#[derive(Clone)]
pub struct CompiledExtension {
    registration: north_extension_host::Registration,
}

impl CompiledExtension {
    /// Validates embedded identity, origin and factory metadata.
    ///
    /// # Errors
    /// Returns an error when embedded metadata fails validation.
    #[allow(
        clippy::too_many_arguments,
        reason = "generated registration mirrors manifest and origin fields"
    )]
    pub fn new(
        id: &str,
        name: &str,
        version: &str,
        description: Option<&str>,
        license: Option<&str>,
        repository: Option<&str>,
        extension_api: &str,
        provides: &[(&str, &str)],
        requires: &[(&str, &str, Cardinality)],
        repository_url: &str,
        revision: &str,
        package: &str,
        manifest_digest: &str,
        factory: ExtensionFactory,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let identity = ExtensionIdentity::new(
            ExtensionId::new(id.to_owned())?,
            ExtensionName::new(name.to_owned())?,
            semver::Version::parse(version)?,
            match description {
                Some(text) => Some(ExtensionDescription::new(text.to_owned())?),
                None => None,
            },
            match license {
                Some(text) => Some(ExtensionLicense::new(text.to_owned())?),
                None => None,
            },
            match repository {
                Some(text) if valid_repository_text(text) => Some(text.to_owned()),
                Some(_) => return Err("invalid extension repository text".into()),
                None => None,
            },
        );
        let mut provided_map = BTreeMap::new();
        for (service_id, service_version) in provides {
            provided_map.insert(
                ServiceId::new((*service_id).to_owned())?,
                ProvidedService::new(semver::Version::parse(service_version)?),
            );
        }
        let mut required_map = BTreeMap::new();
        for (service_id, requirement, cardinality) in requires {
            required_map.insert(
                ServiceId::new((*service_id).to_owned())?,
                RequiredService::new(semver::VersionReq::parse(requirement)?, *cardinality),
            );
        }
        let manifest = ExtensionManifest::new(
            identity,
            ApiCompatibility::new(semver::Version::parse(extension_api)?),
            provided_map,
            required_map,
        );
        if !valid_digest(manifest_digest) {
            return Err("invalid manifest digest".into());
        }
        let origin = north_extension_host::ResolvedGitOrigin::new(
            RepositoryUrl::new(repository_url)?,
            GitRevision::from_str(revision)?,
            PackageName::new(package.to_owned())?,
        );
        Ok(Self {
            registration: north_extension_host::Registration::new(
                manifest,
                Some(origin),
                manifest_digest.to_owned(),
                factory,
            ),
        })
    }

    /// The validated host registration.
    #[must_use]
    pub fn registration(&self) -> &north_extension_host::Registration {
        &self.registration
    }
}

fn valid_repository_text(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 512
        && !text.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn valid_digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// The complete compiled extension composition of one generated host.
#[derive(Clone)]
pub struct CompiledComposition {
    id: String,
    extensions: Vec<CompiledExtension>,
}

impl CompiledComposition {
    /// Validates composition identity and rejects duplicate extensions.
    ///
    /// # Errors
    /// Returns an error when the documented preconditions are not met.
    pub fn new(
        id: impl Into<String>,
        extensions: Vec<CompiledExtension>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let id = id.into();
        if id.is_empty()
            || id.len() > 128
            || id.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err("invalid composition identity".into());
        }
        let mut seen: BTreeSet<ExtensionId> = BTreeSet::new();
        for extension in &extensions {
            if !seen.insert(extension.registration.manifest().id().clone()) {
                return Err("duplicate extension in composition".into());
            }
        }
        Ok(Self { id, extensions })
    }

    /// The composition identity digest.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn registrations(&self) -> Vec<north_extension_host::Registration> {
        self.extensions
            .iter()
            .map(|extension| extension.registration.clone())
            .collect()
    }
}

/// Runs the generated composed host with one compiled composition.
pub fn start_composed(composition: CompiledComposition) -> ExitCode {
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(Box::<dyn std::error::Error>::from)
        .and_then(|runtime| {
            let result = runtime.block_on(entry_composed(composition));
            runtime.shutdown_timeout(Duration::ZERO);
            result
        });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("northd: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Replaces this process with the verified composed host executable.
pub(super) fn exec(artifact: &Path, config: &Path) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let error = std::process::Command::new(artifact)
            .arg("--config")
            .arg(config)
            .exec();
        Err(Box::new(error))
    }
    #[cfg(not(unix))]
    {
        let _ = (artifact, config);
        Err("composed host replacement requires Unix".into())
    }
}

async fn entry_composed(
    composition: CompiledComposition,
) -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let [flag, path] = args.as_slice() else {
        return Err(super::USAGE.into());
    };
    if flag != "--config" {
        return Err(super::USAGE.into());
    }
    let path = std::path::PathBuf::from(path);
    // Signals are subscribed before any owned startup work, including
    // extension initialization; the daemon observes them after readiness.
    let shutdown = shutdown_signal()?;
    let loaded = load_instance(path.clone()).await?;
    let root = north_extension_host::InstanceRoot::for_config(&path)?;
    root.ensure_layout()?;
    let lock = north_extension_host::lockfile::load_optional(&root.lockfile())?.ok_or(
        north_extension_host::HostError::Artifact(
            north_extension_host::error::ArtifactError::Missing,
        ),
    )?;
    if lock.composition() != composition.id() {
        return Err(Box::new(north_extension_host::HostError::Artifact(
            north_extension_host::error::ArtifactError::CompositionMismatch,
        )));
    }
    north_extension_host::verify_embedded(&composition.registrations(), &lock)?;
    let running = north_extension_host::initialize_all(composition.registrations(), &root).await?;
    let served = serve_loaded(loaded, shutdown).await;
    let stopped = running.shutdown().await;
    served?;
    stopped?;
    Ok(())
}
