//! Admission-time configuration failures must not open a connection.

use super::{
    ProviderConfig, ProviderError, authority::Deployment, check_endpoint, is_service_route,
    wire::Adapter,
};
use norte::{
    CacheMechanism, GenerationCapabilities, GenerationSupport, Message, Modality, Model, ModelId,
    ModelRef, ModelRequest, ProviderId, SupportedParam,
    http::{
        AuthScheme, BodyStream, Headers, HttpHead, HttpRequest, HttpResponse, HttpTransport,
        MaxTokensField, Quirk, ServiceBinding, VendorProfile, port::TransportFuture,
    },
    openai::{OpenAiChat, presets},
};
use std::{
    error::Error,
    sync::{Arc, Mutex},
};
use url::Url;

fn deployment(document: &str) -> Result<Deployment, serde_json::Error> {
    serde_json::from_str(document)
}

mod authority;
mod composition;
mod grant;
mod identity;
