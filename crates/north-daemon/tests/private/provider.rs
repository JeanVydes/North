//! Private provider-composition unit tests loaded by the owning module.

//! Admission-time configuration failures must not open a connection.

use super::{
    ProviderError, authority::Deployment, check_endpoint, is_service_route, wire::Adapter,
};
use norte::{
    CacheMechanism, GenerationCapabilities, Message, Modality, Model, ModelId, ModelRef,
    ModelRequest, ProviderId,
    http::{AuthScheme, MaxTokensField, Quirk},
};
use std::{
    error::Error,
    sync::{Arc, Mutex},
};
use url::Url;

fn deployment(document: &str) -> Result<Deployment, serde_json::Error> {
    serde_json::from_str(document)
}

#[path = "provider/authority.rs"]
mod authority;
#[path = "provider/composition.rs"]
mod composition;
#[path = "provider/grant.rs"]
mod grant;
#[path = "provider/identity.rs"]
mod identity;
