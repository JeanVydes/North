//! Rollback diagnostics and failure attribution for extension initialization.

use crate::access::{ErasedService, InitAccess};
use crate::error::HostError;
use crate::host_services::HostServiceSet;
use crate::layout::InstanceRoot;
use crate::registry::Registration;
use north_extension_api::{
    CompositionError, Extension, ExtensionContext, ExtensionDirectory, ExtensionError, ExtensionId,
    ServiceId,
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn bounded_message(error: &ExtensionError) -> String {
    let text = error.to_string();
    if text.len() <= 512 && !text.chars().any(char::is_control) {
        text
    } else {
        "extension failed".to_owned()
    }
}

pub(super) async fn rollback(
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

pub(super) fn with_diagnostics(
    original: HostError,
    extension: &ExtensionId,
    diagnostics: &[String],
) -> HostError {
    if diagnostics.is_empty() {
        return original;
    }
    let joined = diagnostics.join("; ");
    let detail = format!("cleanup failures: {joined}");
    match original {
        HostError::Initialization {
            extension: owner,
            message,
        } => {
            let combined = format!("{message}; {detail}");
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
            let combined = format!("{text}; {detail}");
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

pub(super) async fn initialize_one(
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
