//! Declarative dependency graph validation and ordering.

use north_extension_api::{Cardinality, ExtensionId, ExtensionManifest, ServiceId};
use semver::Version;
use std::collections::{BTreeMap, BTreeSet};

use crate::error::{BuildError, GraphError, HostError};

/// Maximum total declared service relationships in one composition.
pub const MAX_RELATIONSHIPS: usize = 4096;

/// Crates whose contracts must resolve to one source identity.
pub const CANONICAL_CRATES: [&str; 8] = [
    "north-daemon",
    "north-extension-api",
    "norte",
    "norte-core",
    "icr",
    "raep-client",
    "raep-types",
    "raep-server",
];

fn is_canonical(name: &str) -> bool {
    CANONICAL_CRATES.contains(&name) || name.starts_with("raep-") || name.starts_with("norte-")
}

/// One package source identity from a resolved Cargo graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceIdentity {
    /// Cargo package name.
    pub name: String,
    /// Cargo source identity text.
    pub source: String,
}

/// Rejects split source identities for crates with shared contracts.
///
/// # Errors
/// Returns a typed host error when a canonical crate resolves to multiple source identities.
pub fn validate_canonical_identities(packages: &[SourceIdentity]) -> Result<(), HostError> {
    let mut seen: BTreeMap<&str, &str> = BTreeMap::new();
    for package in packages {
        if !is_canonical(&package.name) {
            continue;
        }
        match seen.get(package.name.as_str()) {
            Some(existing) if *existing != package.source.as_str() => {
                return Err(HostError::Build(BuildError::IdentityConflict(
                    package.name.clone(),
                )));
            }
            Some(_) => {}
            None => {
                seen.insert(package.name.as_str(), package.source.as_str());
            }
        }
    }
    Ok(())
}

/// Validates manifests and returns their deterministic initialization order.
///
/// # Errors
/// Returns `GraphError` wrapped as a host error when the graph is invalid.
pub fn validate_and_order(manifests: &[ExtensionManifest]) -> Result<Vec<ExtensionId>, HostError> {
    let order_index = validate(manifests).map_err(HostError::Graph)?;
    Ok(order_index)
}

fn validate(manifests: &[ExtensionManifest]) -> Result<Vec<ExtensionId>, GraphError> {
    let relationships: usize = manifests.iter().fold(0_usize, |total, manifest| {
        total
            .saturating_add(manifest.provides().len())
            .saturating_add(manifest.requires().len())
    });
    if relationships > MAX_RELATIONSHIPS {
        return Err(GraphError::LimitExceeded);
    }
    let mut ids: BTreeSet<&ExtensionId> = BTreeSet::new();
    for manifest in manifests {
        if !ids.insert(manifest.id()) {
            return Err(GraphError::DuplicateExtension(manifest.id().clone()));
        }
    }
    let mut providers: BTreeMap<&ServiceId, Vec<(&ExtensionId, &Version)>> = BTreeMap::new();
    for manifest in manifests {
        for (service, provided) in manifest.provides() {
            providers
                .entry(service)
                .or_default()
                .push((manifest.id(), provided.version()));
        }
    }
    let mut edges: BTreeMap<&ExtensionId, BTreeSet<&ExtensionId>> = BTreeMap::new();
    let mut indegree: BTreeMap<&ExtensionId, usize> = BTreeMap::new();
    for manifest in manifests {
        edges.entry(manifest.id()).or_default();
        indegree.entry(manifest.id()).or_insert(0);
        for (service, required) in manifest.requires() {
            if manifest.provides().contains_key(service) {
                return Err(GraphError::SelfDependency(
                    manifest.id().clone(),
                    service.clone(),
                ));
            }
            let all: &[(&ExtensionId, &Version)] =
                providers.get(service).map_or(&[], Vec::as_slice);
            let compatible: Vec<(&ExtensionId, &Version)> = all
                .iter()
                .copied()
                .filter(|(_, version)| required.version_requirement().matches(version))
                .collect();
            enforce_cardinality(
                manifest.id(),
                service,
                required.cardinality(),
                all.len(),
                compatible.len(),
            )?;
            for (provider, _) in compatible {
                if edges.entry(provider).or_default().insert(manifest.id()) {
                    let degree = indegree.entry(manifest.id()).or_insert(0);
                    *degree = degree.saturating_add(1);
                }
            }
        }
    }
    topological_order(&edges, &indegree)
}

fn enforce_cardinality(
    consumer: &ExtensionId,
    service: &ServiceId,
    cardinality: Cardinality,
    any_providers: usize,
    compatible: usize,
) -> Result<(), GraphError> {
    let missing = |consumer: &ExtensionId| GraphError::MissingDependency {
        service: service.clone(),
        consumer: consumer.clone(),
    };
    let incompatible = |consumer: &ExtensionId| GraphError::IncompatibleVersion {
        service: service.clone(),
        consumer: consumer.clone(),
    };
    match cardinality {
        Cardinality::ExactlyOne => {
            if compatible == 0 && any_providers > 0 {
                Err(incompatible(consumer))
            } else if compatible == 0 {
                Err(missing(consumer))
            } else if compatible > 1 {
                Err(GraphError::AmbiguousService {
                    service: service.clone(),
                    consumer: consumer.clone(),
                })
            } else {
                Ok(())
            }
        }
        Cardinality::ZeroOrOne => {
            if compatible > 1 {
                Err(GraphError::AmbiguousService {
                    service: service.clone(),
                    consumer: consumer.clone(),
                })
            } else {
                Ok(())
            }
        }
        Cardinality::OneOrMore => {
            if compatible == 0 && any_providers > 0 {
                Err(incompatible(consumer))
            } else if compatible == 0 {
                Err(missing(consumer))
            } else {
                Ok(())
            }
        }
        Cardinality::ZeroOrMore => Ok(()),
    }
}

fn topological_order<'a>(
    edges: &BTreeMap<&'a ExtensionId, BTreeSet<&'a ExtensionId>>,
    indegree: &BTreeMap<&'a ExtensionId, usize>,
) -> Result<Vec<ExtensionId>, GraphError> {
    let mut remaining: BTreeMap<&ExtensionId, usize> = indegree.clone();
    let mut ready: BTreeSet<&ExtensionId> = remaining
        .iter()
        .filter(|(_, degree)| **degree == 0)
        .map(|(id, _)| *id)
        .collect();
    let mut order = Vec::with_capacity(remaining.len());
    while let Some(id) = ready.iter().next().copied() {
        ready.remove(id);
        order.push(id.clone());
        if let Some(consumers) = edges.get(id) {
            for consumer in consumers {
                if let Some(degree) = remaining.get_mut(consumer) {
                    *degree = degree.saturating_sub(1);
                    if *degree == 0 {
                        ready.insert(consumer);
                    }
                }
            }
        }
    }
    if order.len() == remaining.len() {
        Ok(order)
    } else {
        let stuck = remaining
            .keys()
            .copied()
            .find(|id| !order.contains(id))
            .or_else(|| remaining.keys().next().copied());
        match stuck {
            Some(id) => Err(GraphError::Cycle(id.clone())),
            None => Ok(order),
        }
    }
}
