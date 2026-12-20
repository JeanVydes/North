//! Authorized, immutable catalog view of one consumer.

use north_inference_api::{BindingDescriptor, ModelCatalog, ModelSelection, SelectionError};
use north_selection::BindingAlias;

/// Authorized, immutable catalog view of one consumer.
pub(super) struct CatalogView {
    pub(super) entries: Vec<BindingDescriptor>,
    pub(super) default: Option<BindingAlias>,
}

impl ModelCatalog for CatalogView {
    fn list(&self) -> Vec<BindingDescriptor> {
        self.entries.clone()
    }

    fn resolve(&self, selection: &ModelSelection) -> Result<BindingDescriptor, SelectionError> {
        match selection {
            ModelSelection::Binding(alias) => self
                .entries
                .iter()
                .find(|entry| &entry.alias == alias)
                .cloned()
                .ok_or_else(|| SelectionError::BindingUnavailable(alias.clone())),
            ModelSelection::Model { provider, model } => {
                let mut matches: Vec<BindingDescriptor> = self
                    .entries
                    .iter()
                    .filter(|entry| {
                        &entry.model.provider == provider && &entry.model.model == model
                    })
                    .cloned()
                    .collect();
                match matches.len() {
                    0 => Err(SelectionError::ModelUnavailable {
                        provider: provider.clone(),
                        model: model.clone(),
                    }),
                    1 => matches.pop().ok_or(SelectionError::ModelUnavailable {
                        provider: provider.clone(),
                        model: model.clone(),
                    }),
                    _ => Err(SelectionError::AmbiguousModel {
                        provider: provider.clone(),
                        model: model.clone(),
                    }),
                }
            }
        }
    }

    fn default_binding(&self) -> Option<BindingDescriptor> {
        self.default.as_ref().and_then(|alias| {
            self.entries
                .iter()
                .find(|entry| &entry.alias == alias)
                .cloned()
        })
    }
}
