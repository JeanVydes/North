//! Materialize operator-authorized inference ports from one immutable ICR snapshot.
//! The host grants ports explicitly; knowledge, credentials and execution authority are distinct.

mod authority;
mod reconcile;
use reconcile::{effective_route, reconcile};
mod evidence;
mod granted;
mod projection;
mod transport;
mod wire;

use authority::Deployment;
use evidence::{EvidenceError, Origin, Selection, Selector, Source, current, established, known};
use icr::Registry;
use norte::{
    GenerationCapabilities, GenerationSupport, InferenceOperation, Modality,
    http::{
        HttpClient, HttpTransport, Quirks, ServiceBinding, TransportPolicy, VendorProfile,
        vendor::{PresetRoute, WirePreset},
    },
};
use north_runtime::{ScopeId, supervisor::BoundModel};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{collections::BTreeMap, fmt, sync::Arc};
use thiserror::Error;
use url::{Host, Url};
use wire::Adapter;

/// Host composition for installed generation wires. The keys are operator-selected local
/// aliases; offering and surface identities belong to ICR. An alias is not an authority.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfig {
    registry: Source,
    activation_limit: std::num::NonZeroUsize,
    deployments: BTreeMap<String, Deployment>,
    bindings: BTreeMap<String, Selector>,
}

impl ProviderConfig {
    /// Materialize every binding installed by the trusted host. Each binding is
    /// selectable per execution, so all of them are resolved and validated; uses
    /// local evidence and named credential references without provider requests.
    ///
    /// # Errors
    /// Rejects unknown references, invalid projections, conflicting knowledge or an
    /// unavailable credential before yielding any executable port.
    pub fn open(self) -> Result<BTreeMap<String, BoundModel>, ProviderError> {
        let transport: Arc<dyn HttpTransport> =
            Arc::new(HttpClient::with_policy(TransportPolicy::without_retries())?);
        self.open_with(&transport)
    }

    fn open_with(
        self,
        transport: &Arc<dyn HttpTransport>,
    ) -> Result<BTreeMap<String, BoundModel>, ProviderError> {
        if self.bindings.is_empty()
            || self.deployments.is_empty()
            || self.bindings.len() > self.activation_limit.get()
            || self.deployments.len() > self.activation_limit.get()
        {
            return Err(ProviderError::Configuration);
        }
        for name in self.deployments.keys().chain(self.bindings.keys()) {
            ScopeId::new(name).map_err(|_| ProviderError::Configuration)?;
        }
        let registry = self.registry.open()?;
        self.bindings
            .into_iter()
            .map(|(name, query)| {
                let deployment = self
                    .deployments
                    .get(&query.deployment)
                    .ok_or(ProviderError::Deployment)?;
                let bound = materialize(&registry, &query, deployment, Arc::clone(transport))?;
                Ok((name, bound))
            })
            .collect()
    }
}

fn materialize(
    dataset: &Registry,
    query: &Selector,
    deployment: &Deployment,
    transport: Arc<dyn HttpTransport>,
) -> Result<BoundModel, ProviderError> {
    let now = current()?;
    let selected = query.resolve(dataset, now)?;
    let adapter = Adapter::for_wire(selected.wire()?)?;
    let endpoint = adapter.generation_endpoint();
    let (caps, quirks) = reconcile(&selected, adapter, now)?;
    let route = effective_route(&selected)?;
    // Only static service-relative records can be materialized on these wires.
    // Other coordinates are not reinterpreted or normalized into an apparent match.
    if !is_service_route(&route) {
        return Err(EvidenceError::Unsupported.into());
    }
    let base = match &selected.origin {
        Origin::Registry { contract, .. } => {
            deployment.destination(established(&contract.base_url)?)?
        }
        Origin::Declared(_) => deployment.destination(deployment.service())?,
    };
    let routes = [PresetRoute::new(
        endpoint,
        &route,
        Some(InferenceOperation::Generation),
    )];
    let preset = WirePreset::new(
        selected.provider()?.clone(),
        selected.wire()?.clone(),
        base.as_str(),
        &routes,
    )?
    .with_auth_requirement(deployment.authentication.clone());
    // Include the effective executable semantics, not evidence timestamps/paths,
    // credential values or the aliases used to locate them.
    let stamp = fingerprint(&(
        "north/executable-generation/v2",
        &selected.origin,
        base,
        &route,
        &deployment.authentication,
        deployment.authority.as_str(),
        &query.conditions,
        &caps,
        &quirks,
    ))?;
    let profile = VendorProfile::builder()
        .preset(preset)
        .quirks(quirks)
        .auth(deployment.credential()?)
        .build()?;
    let url = profile.endpoint(&route)?;
    let model_id = selected.model()?.clone();
    let guard = transport::Egress::new(selected, now, url, transport);
    let binding = ServiceBinding::builder(profile)
        .transport(Arc::new(guard))
        .build()?
        .bind_model(model_id)?;
    let granted = granted::Granted::new(
        adapter.bind(binding, caps.clone())?,
        &caps,
        &deployment.cache_grant(),
    );
    Ok(BoundModel::new(Arc::new(granted), stamp))
}

fn fingerprint(value: &impl Serialize) -> Result<[u8; 32], ProviderError> {
    // Only fixed tuples and SDK ordered maps/sets enter this commitment.
    let mut digest = Sha256::new();
    serde_json::to_writer(&mut digest, value).map_err(|_| ProviderError::Configuration)?;
    Ok(digest.finalize().into())
}

fn is_service_route(route: &str) -> bool {
    !route.is_empty()
        && route.split('/').all(|segment| {
            !segment.is_empty()
                && !matches!(segment, "." | "..")
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(&b))
        })
}

/// Only fixed categories are displayed. Error sources never go to a remote peer.
#[derive(Error)]
pub enum ProviderError {
    /// An operator value or alias is invalid.
    #[error("invalid provider configuration")]
    Configuration,
    /// The authority does not cover the selected service.
    #[error("provider deployment does not match its grant")]
    Deployment,
    /// This composition does not implement the selected scheme or credential header.
    #[error("unsupported provider authentication")]
    Authentication,
    /// The explicitly configured credential is not available or cannot be used.
    #[error("provider credential unavailable")]
    Credential,
    /// The approved snapshot cannot resolve an executable contract.
    #[error("registry binding rejected: {0}")]
    Evidence(#[from] EvidenceError),
    /// A supported native SDK port rejected the composition.
    #[error("SDK rejected the provider binding")]
    Sdk(#[source] Box<norte::Error>),
}

impl From<norte::Error> for ProviderError {
    fn from(error: norte::Error) -> Self {
        Self::Sdk(Box::new(error))
    }
}

impl fmt::Debug for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

fn check_endpoint(url: &Url) -> Result<(), ProviderError> {
    let local = match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    if !(url.scheme() == "https" || (local && url.scheme() == "http"))
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(ProviderError::Configuration);
    }
    Ok(())
}

#[cfg(test)]
mod experimental_http_metrics;
#[cfg(test)]
mod tests;
