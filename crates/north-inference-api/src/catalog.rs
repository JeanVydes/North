//! The read-only catalog of installed, authorized model bindings.

use crate::binding::BindingDescriptor;
use crate::error::SelectionError;
use norte_core::{ModelId, ProviderId};
use north_extension_api::ServiceContract;
use north_selection::BindingAlias;

/// How a consumer names one installed model binding.
#[derive(Clone, Debug)]
pub enum ModelSelection {
    /// Exact local installation alias.
    Binding(BindingAlias),
    /// Native provider and model identities, kept independent.
    Model {
        /// Provider identity; may contain slashes.
        provider: ProviderId,
        /// Model identity; may contain slashes.
        model: ModelId,
    },
}

/// Deterministic, network-free view of the bindings authorized for one
/// consumer.
pub trait ModelCatalog: Send + Sync {
    /// Authorized bindings in deterministic order.
    fn list(&self) -> Vec<BindingDescriptor>;

    /// Resolves one authorized binding.
    ///
    /// # Errors
    /// Distinguishes an unavailable alias, an unavailable model identity and
    /// an ambiguous native identity.
    fn resolve(&self, selection: &ModelSelection) -> Result<BindingDescriptor, SelectionError>;

    /// The explicitly configured default binding, when authorized.
    fn default_binding(&self) -> Option<BindingDescriptor>;
}

/// Marker for the host-owned model catalog service.
pub struct ModelCatalogContract;

impl ServiceContract for ModelCatalogContract {
    type Service = dyn ModelCatalog;

    const ID: &'static str = "north.inference.catalog";
    const VERSION: &'static str = "1.0.0";
}
