//! The host-owned extension registry boundary and lifecycle execution.

use crate::error::HostError;
use crate::graph::validate_and_order;
use crate::layout::InstanceRoot;
use north_extension_api::{
    CompositionError, Extension, ExtensionContext, ExtensionDirectory, ExtensionError, ExtensionId,
    ExtensionManifest, ServiceId,
};
use std::collections::{BTreeMap, BTreeSet};

use crate::access::{ErasedService, InitAccess, OriginKey};
use crate::host_services::{HostServiceSet, HostServiceSource};
use crate::source::ResolvedGitOrigin;

/// One validated registration ready for composition.
#[derive(Clone)]
pub struct Registration {
    manifest: ExtensionManifest,
    origin: Option<ResolvedGitOrigin>,
    manifest_digest: crate::locked::ManifestDigest,
    factory: fn() -> Box<dyn Extension>,
}

impl Registration {
    /// Constructs a registration from a validated manifest and factory.
    pub fn new(
        manifest: ExtensionManifest,
        origin: Option<ResolvedGitOrigin>,
        manifest_digest: crate::locked::ManifestDigest,
        factory: fn() -> Box<dyn Extension>,
    ) -> Self {
        Self {
            manifest,
            origin,
            manifest_digest,
            factory,
        }
    }

    /// The extension manifest.
    #[must_use]
    pub fn manifest(&self) -> &ExtensionManifest {
        &self.manifest
    }

    /// The resolved Git origin, when this registration came from a source.
    #[must_use]
    pub fn origin(&self) -> Option<&ResolvedGitOrigin> {
        self.origin.as_ref()
    }

    /// The manifest digest committed into the composition.
    #[must_use]
    pub fn manifest_digest(&self) -> &crate::locked::ManifestDigest {
        &self.manifest_digest
    }
}

/// Running extension instances and their published services.
///
/// The registry keeps published services alive for the whole composition:
/// consumers hold typed handles to the same instances, and registry-owned
/// references are released only at each provider's shutdown boundary, after
/// every dependent consumer has already shut down.
pub struct RunningExtensions {
    instances: Vec<(ExtensionId, Box<dyn Extension>)>,
    services: BTreeMap<ServiceId, Vec<ErasedService>>,
}

impl RunningExtensions {
    /// Extension identities in initialization order.
    #[must_use]
    pub fn initialized_ids(&self) -> Vec<ExtensionId> {
        self.instances.iter().map(|(id, _)| id.clone()).collect()
    }

    /// Shuts instances down in reverse initialization order.
    ///
    /// A provider's published services stay available while its consumers
    /// shut down and are released right after the provider itself stops.
    /// One failed shutdown never prevents the remaining shutdowns.
    ///
    /// # Errors
    /// Returns a typed host error when an extension fails to shut down.
    pub async fn shutdown(mut self) -> Result<(), HostError> {
        let mut failure: Option<HostError> = None;
        while let Some((id, mut instance)) = self.instances.pop() {
            if let Err(error) = instance.shutdown().await
                && failure.is_none()
            {
                failure = Some(HostError::Shutdown {
                    extension: id.clone(),
                    message: bounded_message(&error),
                });
            }
            self.services.retain(|_, entries| {
                entries.retain(
                    |entry| !matches!(&entry.origin, OriginKey::Extension(owner) if owner == &id),
                );
                !entries.is_empty()
            });
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

fn bounded_message(error: &ExtensionError) -> String {
    let text = error.to_string();
    if text.len() <= 512 && !text.chars().any(char::is_control) {
        text
    } else {
        "extension failed".to_owned()
    }
}

async fn rollback(
    instances: &mut Vec<(ExtensionId, Box<dyn Extension>)>,
    failing: Option<Box<dyn Extension>>,
    failing_id: &ExtensionId,
) -> Vec<String> {
    let mut diagnostics = Vec::new();
    if let Some(mut instance) = failing
        && let Err(error) = instance.shutdown().await
    {
        diagnostics.push(format!("{failing_id}: {}", bounded_message(&error)));
    }
    while let Some((id, mut instance)) = instances.pop() {
        if let Err(error) = instance.shutdown().await {
            diagnostics.push(format!("{id}: {}", bounded_message(&error)));
        }
    }
    diagnostics
}

fn with_diagnostics(
    original: HostError,
    extension: &ExtensionId,
    diagnostics: &[String],
) -> HostError {
    let joined = diagnostics.join("; ");
    let detail = format!("cleanup failures: {joined}");
    match original {
        HostError::Initialization {
            extension: owner,
            message,
        } => {
            let combined = if diagnostics.is_empty() {
                message.clone()
            } else {
                format!("{message}; {detail}")
            };
            HostError::Initialization {
                extension: owner,
                message: if combined.len() <= 512 {
                    combined
                } else {
                    format!("{message} (cleanup failures: {})", diagnostics.len())
                },
            }
        }
        other => {
            let text = other.to_string();
            let combined = if diagnostics.is_empty() {
                text.clone()
            } else {
                format!("{text}; {detail}")
            };
            HostError::Initialization {
                extension: extension.clone(),
                message: if combined.len() <= 512 {
                    combined
                } else {
                    format!("{text} (cleanup failures: {})", diagnostics.len())
                },
            }
        }
    }
}

type InitOutcome = Result<
    (Box<dyn Extension>, Vec<(ServiceId, ErasedService)>),
    (HostError, Option<Box<dyn Extension>>),
>;

async fn initialize_one(
    registration: &Registration,
    root: &InstanceRoot,
    visible: &BTreeMap<ServiceId, Vec<ErasedService>>,
    host: &HostServiceSet,
    reserved: &BTreeSet<ServiceId>,
    id: &ExtensionId,
) -> InitOutcome {
    let dir = root.ensure_extension_dir(id).map_err(|_| {
        (
            HostError::Initialization {
                extension: id.clone(),
                message: "extension directory preparation failed".to_owned(),
            },
            None,
        )
    })?;
    let directory = ExtensionDirectory::new(dir).map_err(|_| {
        (
            HostError::Initialization {
                extension: id.clone(),
                message: "extension directory validation failed".to_owned(),
            },
            None,
        )
    })?;
    let mut instance = (registration.factory)();
    let mut access = InitAccess {
        manifest: registration.manifest(),
        visible,
        host: &host.entries,
        reserved,
        staged: Vec::new(),
    };
    let init_result = {
        let mut context = ExtensionContext::new(directory, &mut access);
        instance.initialize(&mut context).await
    };
    if let Err(error) = init_result {
        return Err((
            HostError::Initialization {
                extension: id.clone(),
                message: bounded_message(&error),
            },
            Some(instance),
        ));
    }
    let staged = std::mem::take(&mut access.staged);
    let declared: BTreeSet<&ServiceId> = registration.manifest().provides().keys().collect();
    let published: BTreeSet<&ServiceId> = staged.iter().map(|(sid, _)| sid).collect();
    if published != declared {
        let missing = declared
            .difference(&published)
            .next()
            .map(|sid| (*sid).clone());
        let error = match missing {
            Some(service) => HostError::Composition(CompositionError::MissingPublication(service)),
            None => HostError::Io,
        };
        return Err((error, Some(instance)));
    }
    Ok((instance, staged))
}

/// Initializes registrations in validated dependency order.
///
/// Graph validation completes before any factory runs. A provider becomes
/// visible only after its full declared publication validates. Every
/// failure after initialization has begun follows one rollback path: the
/// failing instance (when entered) and every previously initialized
/// instance receive shutdown exactly once, in reverse order, and the
/// original failure is preserved with bounded cleanup diagnostics.
///
/// # Errors
/// Returns a typed host error when validation or any extension initialization fails; started instances are stopped in reverse order.
pub async fn initialize_all(
    registrations: Vec<Registration>,
    root: &InstanceRoot,
    host: &dyn HostServiceSource,
) -> Result<RunningExtensions, HostError> {
    let manifests: Vec<ExtensionManifest> =
        registrations.iter().map(|r| r.manifest().clone()).collect();
    let provided = host.provided();
    let reserved: BTreeSet<ServiceId> = provided
        .iter()
        .map(|declaration| declaration.id().clone())
        .collect();
    let order = validate_and_order(&manifests, &provided)?;
    let mut by_id: BTreeMap<ExtensionId, Registration> = BTreeMap::new();
    for registration in registrations {
        by_id.insert(registration.manifest.id().clone(), registration);
    }
    let mut visible: BTreeMap<ServiceId, Vec<ErasedService>> = BTreeMap::new();
    let mut running = RunningExtensions {
        instances: Vec::new(),
        services: BTreeMap::new(),
    };

    for id in &order {
        let registration = by_id
            .get(id)
            .ok_or_else(|| HostError::Graph(crate::error::GraphError::Cycle(id.clone())))?;
        let host_set = match host.services_for(id) {
            Ok(host_set) => host_set,
            Err(error) => {
                let mut instances = std::mem::take(&mut running.instances);
                let diagnostics = rollback(&mut instances, None, id).await;
                drop(visible);
                return Err(with_diagnostics(error, id, diagnostics.as_slice()));
            }
        };
        match initialize_one(registration, root, &visible, &host_set, &reserved, id).await {
            Ok((instance, staged)) => {
                for (service, erased) in staged {
                    visible.entry(service).or_default().push(erased);
                }
                running.instances.push((id.clone(), instance));
            }
            Err((original, failing)) => {
                let mut instances = std::mem::take(&mut running.instances);
                let diagnostics = rollback(&mut instances, failing, id).await;
                drop(visible);
                return Err(with_diagnostics(original, id, diagnostics.as_slice()));
            }
        }
    }
    running.services = visible;
    Ok(running)
}
