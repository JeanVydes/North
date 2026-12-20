//! Extension listing and graph reporting from locked state.

use crate::commands::CANONICAL_NORTH_SOURCE;
use crate::config::Activation;
use crate::error::{ArtifactError, HostError};
use crate::layout::InstanceRoot;
use crate::lockfile;
use crate::source::RepositoryUrl;
use north_extension_api::{ExtensionId, ServiceId};
use semver::VersionReq;
use std::fmt::Write as _;
use std::path::Path;
use std::str::FromStr;

/// Synchronization state of one listed declaration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListState {
    /// The declaration matches a synchronized locked origin.
    Resolved,
    /// No locked origin matches this declaration.
    Unresolved,
    /// The declaration is disabled in the active configuration.
    Disabled,
}

/// One configured extension as reported by `list`.
#[derive(Clone, Debug)]
pub struct ListEntry {
    /// Local alias.
    pub alias: north_extension_api::ExtensionAlias,
    /// Activation state.
    pub activation: Activation,
    /// Synchronization state of this declaration.
    pub state: ListState,
    /// Canonical identity when a locked origin matches this declaration.
    pub identity: Option<ExtensionId>,
    /// Resolved revision text when a locked origin matches.
    pub revision: Option<String>,
    /// Declared source description.
    pub source: String,
}

/// Lists configured extensions without initializing any of them.
///
/// # Errors
/// Returns an error when the documented preconditions are not met.
pub fn list(config_path: &Path) -> Result<Vec<ListEntry>, HostError> {
    let config = crate::config::load(config_path)?;
    let root = InstanceRoot::for_config(config_path)?;
    let lock = lockfile::load_optional(&root.lockfile())?;
    let mut entries = Vec::with_capacity(config.declarations().len());
    for declaration in config.declarations() {
        // Locked identity follows the canonical origin, never the alias:
        // renaming an alias keeps its identity, while changing repository,
        // revision or package loses unrelated locked metadata.
        let locked = lock.as_ref().and_then(|lock| {
            declaration.git().and_then(|git| {
                lock.extensions().iter().find(|item| {
                    item.origin().repository() == git.repository()
                        && item.origin().revision() == git.revision()
                        && item.origin().package() == git.package()
                })
            })
        });
        let state = if declaration.activation() == Activation::Disabled {
            ListState::Disabled
        } else if locked.is_some() {
            ListState::Resolved
        } else {
            ListState::Unresolved
        };
        let source = match declaration.source() {
            crate::config::ExtensionSource::Git(git) => format!(
                "git {}@{} package {}",
                git.repository(),
                git.revision(),
                git.package()
            ),
            crate::config::ExtensionSource::Registry(registry) => {
                format!("registry {}", registry.name())
            }
        };
        entries.push(ListEntry {
            alias: declaration.alias().clone(),
            activation: declaration.activation(),
            state,
            identity: locked.map(|item| item.identity().clone()),
            revision: locked.map(|item| item.origin().revision().as_str().to_owned()),
            source,
        });
    }
    Ok(entries)
}

/// Renders list entries as stable tab-separated lines.
#[must_use]
pub fn render_list(entries: &[ListEntry]) -> String {
    let mut out = String::new();
    for entry in entries {
        let activation = match entry.activation {
            Activation::Enabled => "enabled",
            Activation::Disabled => "disabled",
        };
        let state = match entry.state {
            ListState::Resolved => "resolved",
            ListState::Unresolved => "unresolved",
            ListState::Disabled => "disabled",
        };
        let identity = entry
            .identity
            .as_ref()
            .map_or("unresolved", |id| id.as_str());
        let revision = entry.revision.as_deref().unwrap_or("-");
        let _ = writeln!(
            out,
            "{}\t{activation}\t{state}\t{identity}\t{revision}\t{}",
            entry.alias, entry.source
        );
    }
    out
}

/// One resolved dependency edge.
#[derive(Clone, Debug)]
pub struct GraphEdge {
    /// Providing origin: an extension or the host.
    pub provider: north_extension_api::ServiceOrigin,
    /// Requiring extension.
    pub consumer: ExtensionId,
    /// Service identity.
    pub service: ServiceId,
    /// Declared cardinality.
    pub cardinality: north_extension_api::Cardinality,
}

/// Reports resolved dependency edges from the lockfile.
///
/// # Errors
/// Returns an error when the documented preconditions are not met.
pub fn graph(
    config_path: &Path,
    host_provided: &std::collections::BTreeSet<crate::host_services::HostServiceDeclaration>,
) -> Result<Vec<GraphEdge>, HostError> {
    let config = crate::config::load(config_path)?;
    if !config.any_enabled() {
        return Ok(Vec::new());
    }
    let root = InstanceRoot::for_config(config_path)?;
    let lock = lockfile::load_optional(&root.lockfile())?.ok_or(crate::error::HostError::Lock(
        crate::error::LockError::Missing,
    ))?;
    if lock.declaration_digest() != &lockfile::declaration_digest(&config) {
        return Err(HostError::Artifact(ArtifactError::StaleDeclarations));
    }
    let mut edges = Vec::new();
    for consumer in lock.extensions() {
        for required in consumer.requires() {
            let requirement = VersionReq::parse(required.version())
                .map_err(|_| HostError::Lock(crate::error::LockError::Format))?;
            for provider in lock.extensions() {
                for provided in provider.provides() {
                    if provided.id() == required.id() && requirement.matches(provided.version()) {
                        edges.push(GraphEdge {
                            provider: north_extension_api::ServiceOrigin::Extension(
                                provider.identity().clone(),
                            ),
                            consumer: consumer.identity().clone(),
                            service: required.id().clone(),
                            cardinality: required.cardinality(),
                        });
                    }
                }
            }
        }
    }
    for consumer in lock.extensions() {
        for required in consumer.requires() {
            // Only a version-compatible host declaration is a resolved
            // dependency; an incompatible one is never presented as one.
            let requirement = semver::VersionReq::parse(required.version())
                .map_err(|_| HostError::Lock(crate::error::LockError::Format))?;
            let compatible = host_provided.iter().any(|declaration| {
                declaration.id() == required.id() && requirement.matches(declaration.version())
            });
            if compatible {
                edges.push(GraphEdge {
                    provider: north_extension_api::ServiceOrigin::Host,
                    consumer: consumer.identity().clone(),
                    service: required.id().clone(),
                    cardinality: required.cardinality(),
                });
            }
        }
    }
    edges.sort_by(|a, b| {
        a.provider
            .cmp(&b.provider)
            .then_with(|| a.consumer.cmp(&b.consumer))
            .then_with(|| a.service.cmp(&b.service))
    });
    Ok(edges)
}

/// Renders graph edges as stable tab-separated lines.
#[must_use]
pub fn render_graph(edges: &[GraphEdge]) -> String {
    let mut out = String::new();
    for edge in edges {
        let cardinality = match edge.cardinality {
            north_extension_api::Cardinality::ExactlyOne => "exactly-one",
            north_extension_api::Cardinality::ZeroOrOne => "zero-or-one",
            north_extension_api::Cardinality::OneOrMore => "one-or-more",
            north_extension_api::Cardinality::ZeroOrMore => "zero-or-more",
        };
        let provider = match &edge.provider {
            north_extension_api::ServiceOrigin::Extension(id) => id.to_string(),
            north_extension_api::ServiceOrigin::Host => "host".to_owned(),
        };
        let _ = writeln!(
            out,
            "{provider}\t->\t{}\t{}\t{cardinality}",
            edge.consumer, edge.service
        );
    }
    out
}

/// Canonical North source URL used when none is selected.
///
/// # Errors
/// Returns an error when the documented preconditions are not met.
pub fn canonical_north_source() -> Result<RepositoryUrl, HostError> {
    RepositoryUrl::from_str(CANONICAL_NORTH_SOURCE)
        .map_err(|_| HostError::Source(crate::error::SourceError::InvalidUrl))
}
