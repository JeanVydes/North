//! Host-owned inference services and reserved identities.

use crate::inference::activation::Activation;
use crate::inference::catalog::CatalogView;
use crate::inference::service::InferenceView;
use north_extension_api::ExtensionId;
use north_extension_host::HostServiceDeclaration;
use north_extension_host::{HostServiceSet, HostServiceSource};
use north_inference_api::{
    BindingDescriptor, HOST_SERVICES, InferenceContract, ModelCatalogContract,
};
use north_runtime::supervisor::{BoundModel, Supervisor};
use north_runtime::{Owner, Store};
use north_selection::BindingAlias;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Shared lifetime and continuity authority of the inference services.
pub(crate) struct InferenceLifetime {
    pub(crate) activation: Arc<Activation>,
    pub(crate) revoked: CancellationToken,
    pub(crate) provenance: Arc<crate::inference::provenance::Provenance>,
    pub(crate) blobs: Arc<dyn norte::BlobStore>,
}

/// Host services for one daemon instance.
pub(crate) struct InferenceServices<S: Store> {
    bindings: BTreeMap<BindingAlias, BoundModel>,
    default: Option<BindingAlias>,
    grants: BTreeMap<ExtensionId, BTreeSet<BindingAlias>>,
    supervisor: Supervisor<S>,
    owner: Owner,
    activation: Arc<Activation>,
    revoked: CancellationToken,
    reserved: BTreeSet<HostServiceDeclaration>,
    provenance: Arc<crate::inference::provenance::Provenance>,
    blobs: Arc<dyn norte::BlobStore>,
}

impl<S: Store> InferenceServices<S> {
    pub(crate) fn new(
        bindings: BTreeMap<BindingAlias, BoundModel>,
        default: Option<BindingAlias>,
        grants: BTreeMap<ExtensionId, BTreeSet<BindingAlias>>,
        supervisor: Supervisor<S>,
        owner: Owner,
        lifetime: InferenceLifetime,
    ) -> Result<Self, north_extension_api::CompositionError> {
        Ok(Self {
            bindings,
            default,
            grants,
            supervisor,
            owner,
            activation: lifetime.activation,
            revoked: lifetime.revoked,
            reserved: reserved_declarations()?,
            provenance: lifetime.provenance,
            blobs: lifetime.blobs,
        })
    }
}

impl<S: Store + Send + Sync + 'static> HostServiceSource for InferenceServices<S> {
    fn provided(&self) -> BTreeSet<HostServiceDeclaration> {
        self.reserved.clone()
    }

    fn services_for(
        &self,
        extension: &ExtensionId,
    ) -> Result<HostServiceSet, north_extension_host::HostError> {
        let granted = self.grants.get(extension).cloned().unwrap_or_default();
        let entries: Vec<BindingDescriptor> = self
            .bindings
            .iter()
            .filter(|(alias, _)| granted.contains(*alias))
            .map(|(alias, binding)| BindingDescriptor {
                alias: alias.clone(),
                model: binding.reference().clone(),
                capabilities: binding.capabilities().clone(),
            })
            .collect();
        let default = self.default.clone().filter(|alias| granted.contains(alias));
        let mut set = HostServiceSet::new();
        set.provide::<ModelCatalogContract>(Arc::new(CatalogView { entries, default }))?;
        set.provide::<InferenceContract>(Arc::new(InferenceView {
            extension: extension.clone(),
            bindings: self.bindings.clone(),
            granted,
            supervisor: self.supervisor.clone(),
            owner: self.owner.clone(),
            activation: Arc::clone(&self.activation),
            revoked: self.revoked.clone(),
            provenance: Arc::clone(&self.provenance),
            blobs: Arc::clone(&self.blobs),
        }))?;
        Ok(set)
    }
}

/// Canonical host service declarations, derived from the single inference
/// declaration list.
///
/// # Errors
/// Returns a composition error only if the canonical constants are invalid.
pub(crate) fn reserved_declarations()
-> Result<BTreeSet<HostServiceDeclaration>, north_extension_api::CompositionError> {
    HOST_SERVICES
        .iter()
        .map(|service| {
            let id = std::str::FromStr::from_str(service.id)
                .map_err(|_| north_extension_api::CompositionError::InvalidContractId)?;
            let version = semver::Version::parse(service.version)
                .map_err(|_| north_extension_api::CompositionError::InvalidContractId)?;
            Ok(HostServiceDeclaration::from_parts(id, version))
        })
        .collect()
}
