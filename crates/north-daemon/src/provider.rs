//! Materialize operator-authorized inference ports from one immutable ICR snapshot.
//! The host grants ports explicitly; knowledge, credentials and execution authority are distinct.

mod authority;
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
    let guard = transport::Egress::new(selected, url, transport);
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

/// Complete the resolved evidence with authorized operator declarations:
/// absent properties may be filled, a different value is a contradiction.
fn reconcile(
    selected: &Selection,
    adapter: Adapter,
    now: jiff::Timestamp,
) -> Result<(GenerationCapabilities, Quirks), ProviderError> {
    let (caps, quirks) = match &selected.origin {
        Origin::Registry {
            contract, declared, ..
        } => {
            let (caps, quirks, negatives) =
                projection::project(contract, &selected.scope, adapter, now)?;
            let caps = match declared
                .as_ref()
                .and_then(|value| value.capabilities.as_ref())
            {
                Some(declared_caps) => merge_caps(&caps, declared_caps, &negatives)?,
                None => caps,
            };
            let quirks = match declared {
                Some(declared) => merge_quirks(quirks, &declared.quirks)?,
                None => quirks,
            };
            // Declared quirks join after the facts check inside projection, so
            // re-validate the merged set against established generation facts.
            projection::validate_against_facts(&quirks, contract)?;
            (caps, quirks)
        }
        Origin::Declared(declared) => (
            declared
                .capabilities
                .clone()
                .ok_or(EvidenceError::Unknown)?,
            declared.quirks.clone(),
        ),
    };
    require_text(&caps)?;
    if quirks.iter().any(|value| !adapter.supports(value)) {
        return Err(EvidenceError::Unsupported.into());
    }
    Ok((caps, quirks))
}

/// This host's generation profile is text I/O; a composition without established
/// text on both sides is not materializable here.
fn require_text(caps: &GenerationCapabilities) -> Result<(), EvidenceError> {
    let modalities = caps.modalities();
    let has_text = modalities.input().contains_key(&Modality::Text)
        && modalities.output().contains(&Modality::Text);
    if has_text {
        Ok(())
    } else {
        Err(EvidenceError::Unsupported)
    }
}

/// Per-element precedence: established positives are kept, established
/// negatives refuse a declaration claiming them, and elements the evidence
/// leaves unknown may be completed by the declaration. Scalars complete
/// only from absence and dispute on differing established values.
fn merge_caps(
    projected: &GenerationCapabilities,
    declared: &GenerationCapabilities,
    negatives: &projection::Negatives,
) -> Result<GenerationCapabilities, EvidenceError> {
    let mut caps = GenerationCapabilities::builder();
    for side in [projected, declared] {
        let modalities = side.modalities();
        let foreign = modalities
            .input()
            .keys()
            .chain(modalities.output())
            .any(|modality| *modality != Modality::Text);
        if foreign {
            return Err(EvidenceError::Unsupported);
        }
    }
    let projected_input = projected.modalities().input().get(&Modality::Text);
    let declared_input = declared.modalities().input().get(&Modality::Text);
    if let Some(limits) = projected_input.or(declared_input) {
        caps = caps.input_limits(Modality::Text, limits.clone());
    }
    let projected_out = projected.modalities().output().contains(&Modality::Text);
    let declared_out = declared.modalities().output().contains(&Modality::Text);
    if projected_out || declared_out {
        caps = caps.output(Modality::Text);
    }
    let generation = merge_set(
        projected.generation().supported(),
        declared.generation().supported(),
        &negatives.params,
    )?;
    let complete = if projected.generation().supported().is_empty() {
        declared.generation().is_complete()
    } else {
        projected.generation().is_complete()
    };
    let reasoning = merge_reasoning(projected.reasoning(), declared.reasoning(), negatives)?;
    caps = caps
        .generation(
            GenerationSupport::builder()
                .supported_parameters(generation.iter().copied())
                .complete(complete)
                .build(),
        )
        .reasoning(reasoning)
        .tool_kinds(
            merge_set(
                projected.tool_kinds(),
                declared.tool_kinds(),
                &negatives.tool_kinds,
            )?
            .iter()
            .copied(),
        )
        .features(
            merge_set(
                projected.features(),
                declared.features(),
                &negatives.features,
            )?
            .iter()
            .copied(),
        )
        .cache_mechanisms(
            merge_set(
                projected.cache_mechanisms(),
                declared.cache_mechanisms(),
                &negatives.cache,
            )?
            .iter()
            .copied(),
        );
    if let Some(value) = fill_option(projected.streaming(), declared.streaming())? {
        caps = caps.streaming(value);
    }
    if let Some(value) = fill_option(projected.max_context(), declared.max_context())? {
        caps = caps.max_context(value);
    }
    if let Some(value) = fill_option(projected.max_output(), declared.max_output())? {
        caps = caps.max_output(value);
    }
    if let Some(value) = fill_option(projected.min_output(), declared.min_output())? {
        caps = caps.min_output(value);
    }
    for mode in merge_set(
        projected.structured_output(),
        declared.structured_output(),
        &negatives.structured,
    )? {
        caps = caps.structured_output(mode);
    }
    caps.build().map_err(|_| EvidenceError::Disputed)
}

/// Reasoning merges subfield by subfield: efforts union, budget fills from
/// absence, and an established refusal of disabling disputes a declaration.
fn merge_reasoning(
    projected: &norte::Reasoning,
    declared: &norte::Reasoning,
    negatives: &projection::Negatives,
) -> Result<norte::Reasoning, EvidenceError> {
    if negatives.can_disable && declared.can_disable() {
        return Err(EvidenceError::Disputed);
    }
    let mut builder = norte::Reasoning::builder()
        .supported(projected.supported() || declared.supported())
        .can_disable(!negatives.can_disable && (projected.can_disable() || declared.can_disable()))
        .efforts(projected.efforts().union(declared.efforts()).copied())
        .supports_budget(projected.supports_budget() || declared.supports_budget());
    if let Some(level) = fill_option(projected.default_effort(), declared.default_effort())? {
        builder = builder.default_effort(level);
    }
    if let Some(budget) = fill_option(projected.max_budget(), declared.max_budget())? {
        builder = builder.max_budget(budget);
    }
    builder.build().map_err(|_| EvidenceError::Disputed)
}

/// Union per element, refusing any element the evidence establishes as
/// unsupported. Absence from the projected set alone is unknown, not refusal.
fn merge_set<T: PartialEq + Ord + Copy>(
    projected: &std::collections::BTreeSet<T>,
    declared: &std::collections::BTreeSet<T>,
    negatives: &std::collections::BTreeSet<T>,
) -> Result<std::collections::BTreeSet<T>, EvidenceError> {
    if declared.iter().any(|value| negatives.contains(value)) {
        return Err(EvidenceError::Disputed);
    }
    Ok(projected.union(declared).copied().collect())
}

fn fill_option<T: PartialEq + Copy>(
    projected: Option<T>,
    declared: Option<T>,
) -> Result<Option<T>, EvidenceError> {
    match (projected, declared) {
        (Some(value), Some(other)) if value != other => Err(EvidenceError::Disputed),
        (Some(value), _) => Ok(Some(value)),
        (None, value) => Ok(value),
    }
}

/// One quirk per semantic category: an operator may add a category the
/// evidence does not assert, never a second value for the same one.
fn merge_quirks(mut asserted: Quirks, declared: &Quirks) -> Result<Quirks, EvidenceError> {
    for quirk in declared {
        let category = icr::records::quirk_category(quirk).ok_or(EvidenceError::Unsupported)?;
        match asserted
            .iter()
            .find(|other| icr::records::quirk_category(other) == Some(category))
        {
            Some(existing) if existing != quirk => return Err(EvidenceError::Disputed),
            Some(_) => {}
            None => {
                asserted.insert(quirk.clone());
            }
        }
    }
    Ok(asserted)
}

fn effective_route(selected: &Selection) -> Result<String, EvidenceError> {
    match &selected.origin {
        Origin::Registry {
            contract, declared, ..
        } => match known(&contract.route)? {
            Some(route) => {
                if declared
                    .as_ref()
                    .and_then(|declared| declared.route.as_ref())
                    .is_some_and(|declared| declared != route)
                {
                    return Err(EvidenceError::Disputed);
                }
                Ok(route.clone())
            }
            None => declared
                .as_ref()
                .and_then(|declared| declared.route.clone())
                .ok_or(EvidenceError::Unknown),
        },
        Origin::Declared(declared) => declared.route.clone().ok_or(EvidenceError::Unknown),
    }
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
