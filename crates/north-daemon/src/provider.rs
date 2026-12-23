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
use evidence::{
    Declared, EvidenceError, Origin, Selection, Selector, Source, current, established, known,
};
use icr::Registry;
use norte::{
    GenerationCapabilities, InferenceOperation, Modality, ModelId, ProviderId, WireFamily,
    http::{
        HttpClient, HttpTransport, Quirks, ServiceBinding, TransportPolicy, VendorProfile,
        vendor::{PresetRoute, WirePreset},
    },
};
use north_runtime::{ScopeId, supervisor::BoundModel};
use north_selection::BindingAlias;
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
    bindings: BTreeMap<BindingAlias, Selector>,
}

impl ProviderConfig {
    /// Materialize every binding installed by the trusted host. Each binding is
    /// selectable per execution, so all of them are resolved and validated; uses
    /// local evidence and named credential references without provider requests.
    ///
    /// # Errors
    /// Rejects unknown references, invalid projections, conflicting knowledge or an
    /// unavailable credential before yielding any executable port.
    pub fn open(self) -> Result<BTreeMap<BindingAlias, BoundModel>, ProviderError> {
        let transport: Arc<dyn HttpTransport> =
            Arc::new(HttpClient::with_policy(TransportPolicy::without_retries())?);
        self.open_with(&transport)
    }

    /// Whether this composition installs the given local alias.
    pub(crate) fn installs(&self, alias: &BindingAlias) -> bool {
        self.bindings.contains_key(alias)
    }

    fn open_with(
        self,
        transport: &Arc<dyn HttpTransport>,
    ) -> Result<BTreeMap<BindingAlias, BoundModel>, ProviderError> {
        if self.bindings.is_empty()
            || self.deployments.is_empty()
            || self.bindings.len() > self.activation_limit.get()
            || self.deployments.len() > self.activation_limit.get()
        {
            return Err(ProviderError::Configuration);
        }
        // A deployment name is an operator-owned authority label, not a
        // binding alias; binding aliases are already validated by their type.
        for name in self.deployments.keys() {
            ScopeId::new(name.clone()).map_err(|_| ProviderError::Configuration)?;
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
    let provider = selected.provider()?.clone();
    let wire = selected.wire()?.clone();
    let model_id = selected.model()?.clone();
    let adapter = Adapter::for_wire(&wire)?;
    let endpoint = adapter.generation_endpoint();
    let (caps, quirks) = reconcile(&selected, adapter, now)?;
    let cache_grant = deployment.cache_grant();
    let route = effective_route(&selected)?;
    // Only static service-relative records can be materialized on these wires.
    // Other coordinates are not reinterpreted or normalized into an apparent match.
    if !is_service_route(&route) {
        return Err(EvidenceError::Unsupported.into());
    }
    let (service, base) = match &selected.origin {
        Origin::Registry {
            contract, declared, ..
        } if selected.registry_identity_applies() => {
            let service = match declared.as_deref().and_then(Declared::base_url) {
                Some(service) => service,
                None => established(&contract.base_url)?,
            };
            (service, deployment.destination(service)?)
        }
        Origin::Registry { declared, .. } => {
            let service = declared
                .as_deref()
                .and_then(Declared::base_url)
                .unwrap_or_else(|| deployment.service());
            (service, deployment.destination(service)?)
        }
        Origin::Declared(declared) => {
            let service = declared.base_url().unwrap_or_else(|| deployment.service());
            (service, deployment.destination(service)?)
        }
    };
    let routes = [PresetRoute::new(
        endpoint,
        &route,
        Some(InferenceOperation::Generation),
    )];
    let preset = WirePreset::new(provider.clone(), wire.clone(), base.as_str(), &routes)?
        .with_auth_requirement(deployment.authentication.clone());
    // Commit the effective executable identity: what a later execution must
    // share. Evidence provenance, validity windows, local aliases and
    // credential values are deliberately outside this commitment.
    let stamp = fingerprint(&ExecutableIdentity {
        version: "north/executable-generation/v2",
        provider: &provider,
        wire: &wire,
        model: &model_id,
        service,
        destination: base,
        route: &route,
        authority: deployment.authority.as_str(),
        authentication: &deployment.authentication,
        capabilities: &caps,
        quirks: &quirks,
        cache_grant: &cache_grant,
    })?;
    let profile = VendorProfile::builder()
        .preset(preset)
        .quirks(quirks.clone())
        .auth(deployment.credential()?)
        .build()?;
    let url = profile.endpoint(&route)?;
    let guard = transport::Egress::new(selected, now, url, transport);
    let binding = ServiceBinding::builder(profile)
        .transport(Arc::new(guard))
        .build()?
        .bind_model(model_id)?;
    let granted = granted::Granted::new(
        adapter.bind(binding, caps.clone())?,
        &caps,
        &cache_grant,
        &quirks,
    );
    Ok(BoundModel::new(Arc::new(granted), stamp))
}

/// The effective identity of one executable binding, committed by its
/// fingerprint. Two executions are continuity-compatible only when every
/// field here matches; provenance is kept outside it.
#[derive(Serialize)]
struct ExecutableIdentity<'a> {
    version: &'static str,
    provider: &'a ProviderId,
    wire: &'a WireFamily,
    model: &'a ModelId,
    service: &'a Url,
    destination: &'a Url,
    route: &'a str,
    authority: &'a str,
    authentication: &'a norte::http::AuthRequirement,
    capabilities: &'a GenerationCapabilities,
    quirks: &'a Quirks,
    cache_grant: &'a std::collections::BTreeSet<norte::CacheMechanism>,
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
#[path = "../tests/private/provider.rs"]
mod tests;
