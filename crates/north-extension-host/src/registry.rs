//! The host-owned extension registry boundary and lifecycle execution.

use crate::error::HostError;
use crate::graph::validate_and_order;
use crate::layout::InstanceRoot;
use north_extension_api::{
    CompositionError, Extension, ExtensionContext, ExtensionDirectory, ExtensionError, ExtensionId,
    ExtensionManifest, ServiceId,
};
use std::collections::{BTreeMap, BTreeSet};

use crate::access::{ErasedService, InitAccess};
use crate::source::ResolvedGitOrigin;

/// One validated registration ready for composition.
#[derive(Clone)]
pub struct Registration {
    manifest: ExtensionManifest,
    origin: Option<ResolvedGitOrigin>,
    manifest_digest: String,
    factory: fn() -> Box<dyn Extension>,
}

impl Registration {
    /// Constructs a registration from a validated manifest and factory.
    pub fn new(
        manifest: ExtensionManifest,
        origin: Option<ResolvedGitOrigin>,
        manifest_digest: String,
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
    pub fn manifest_digest(&self) -> &str {
        &self.manifest_digest
    }
}

/// Running extension instances in initialization order.
pub struct RunningExtensions {
    instances: Vec<(ExtensionId, Box<dyn Extension>)>,
}

impl RunningExtensions {
    /// Extension identities in initialization order.
    #[must_use]
    pub fn initialized_ids(&self) -> Vec<ExtensionId> {
        self.instances.iter().map(|(id, _)| id.clone()).collect()
    }

    /// Shuts instances down in reverse initialization order.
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
                    extension: id,
                    message: bounded_message(&error),
                });
            }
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

/// Initializes registrations in validated dependency order.
///
/// Graph validation completes before any factory runs. A provider becomes
/// visible only after its full declared publication validates; on failure
/// the failing instance and every previously initialized instance are shut
/// down in reverse order.
///
/// # Errors
/// Returns a typed host error when validation or any extension initialization fails; started instances are stopped in reverse order.
pub async fn initialize_all(
    registrations: Vec<Registration>,
    root: &InstanceRoot,
) -> Result<RunningExtensions, HostError> {
    let manifests: Vec<ExtensionManifest> =
        registrations.iter().map(|r| r.manifest().clone()).collect();
    let order = validate_and_order(&manifests)?;
    let mut by_id: BTreeMap<ExtensionId, Registration> = BTreeMap::new();
    for registration in registrations {
        by_id.insert(registration.manifest.id().clone(), registration);
    }
    let mut visible: BTreeMap<ServiceId, Vec<ErasedService>> = BTreeMap::new();
    let mut running = RunningExtensions {
        instances: Vec::new(),
    };

    for id in &order {
        let registration = by_id
            .get(id)
            .ok_or_else(|| HostError::Graph(crate::error::GraphError::Cycle(id.clone())))?;
        let dir = root.ensure_extension_dir(id)?;
        let directory = ExtensionDirectory::new(dir).map_err(|_| HostError::Io)?;
        let mut instance = (registration.factory)();
        let mut access = InitAccess {
            manifest: registration.manifest(),
            visible: &visible,
            staged: Vec::new(),
        };
        let init_result = {
            let mut context = ExtensionContext::new(directory, &mut access);
            instance.initialize(&mut context).await
        };
        if let Err(error) = init_result {
            let _ = instance.shutdown().await;
            let _ = RunningExtensions {
                instances: std::mem::take(&mut running.instances),
            }
            .shutdown()
            .await;
            return Err(HostError::Initialization {
                extension: id.clone(),
                message: bounded_message(&error),
            });
        }
        let staged = std::mem::take(&mut access.staged);
        let declared: BTreeSet<&ServiceId> = registration.manifest().provides().keys().collect();
        let published: BTreeSet<&ServiceId> = staged.iter().map(|(sid, _)| sid).collect();
        if published != declared {
            let missing = declared
                .difference(&published)
                .next()
                .map(|sid| (*sid).clone());
            let _ = instance.shutdown().await;
            let _ = RunningExtensions {
                instances: std::mem::take(&mut running.instances),
            }
            .shutdown()
            .await;
            return Err(match missing {
                Some(service) => {
                    HostError::Composition(CompositionError::MissingPublication(service))
                }
                // Undeclared publications are rejected during publish, so a
                // set mismatch without a missing service cannot arise here.
                None => HostError::Io,
            });
        }
        for (service, erased) in staged {
            visible.entry(service).or_default().push(erased);
        }
        running.instances.push((id.clone(), instance));
    }
    Ok(running)
}
