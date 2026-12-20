//! Host-owned inference services and reserved identities.

use crate::inference::activation::Activation;
use crate::inference::catalog::CatalogView;
use crate::inference::service::InferenceView;
use north_extension_api::{ExtensionId, ServiceId};
use north_extension_host::{HostServiceSet, HostServiceSource};
use north_inference_api::{
    BindingDescriptor, InferenceContract, ModelCatalogContract, RESERVED_SERVICES,
};
use north_runtime::supervisor::{BoundModel, Supervisor};
use north_runtime::{Owner, Store};
use north_selection::BindingAlias;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Host services for one daemon instance.
pub(crate) struct InferenceServices<S: Store> {
    bindings: BTreeMap<BindingAlias, BoundModel>,
    default: Option<BindingAlias>,
    grants: BTreeMap<ExtensionId, BTreeSet<BindingAlias>>,
    supervisor: Supervisor<S>,
    owner: Owner,
    activation: Arc<Activation>,
    revoked: CancellationToken,
    reserved: BTreeSet<ServiceId>,
}

impl<S: Store> InferenceServices<S> {
    pub(crate) fn new(
        bindings: BTreeMap<BindingAlias, BoundModel>,
        default: Option<BindingAlias>,
        grants: BTreeMap<ExtensionId, BTreeSet<BindingAlias>>,
        supervisor: Supervisor<S>,
        owner: Owner,
        activation: Arc<Activation>,
        revoked: CancellationToken,
    ) -> Result<Self, north_extension_api::CompositionError> {
        Ok(Self {
            bindings,
            default,
            grants,
            supervisor,
            owner,
            activation,
            revoked,
            reserved: reserved_ids()?,
        })
    }
}

impl<S: Store + Send + Sync + 'static> HostServiceSource for InferenceServices<S> {
    fn provided(&self) -> BTreeSet<ServiceId> {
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
        }))?;
        Ok(set)
    }
}

fn reserved_ids() -> Result<BTreeSet<ServiceId>, north_extension_api::CompositionError> {
    RESERVED_SERVICES
        .iter()
        .map(|id| {
            std::str::FromStr::from_str(id)
                .map_err(|_| north_extension_api::CompositionError::InvalidContractId)
        })
        .collect()
}

/// Canonical reserved service identities owned by the host.
///
/// # Errors
/// Returns a composition error only if the canonical constants are invalid.
pub(crate) fn reserved_services()
-> Result<BTreeSet<ServiceId>, north_extension_api::CompositionError> {
    reserved_ids()
}
