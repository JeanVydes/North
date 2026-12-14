//! A single host-selected text binding. Neither SDK declarations nor registry
//! evidence authorize a caller. Only the supervisor can dispatch a reserved call.

mod evidence;
mod stream;

use std::{env, fmt, sync::Arc};

use norte::{
    GenerationCapabilities, Modality, ModelId, ProviderId, StreamingGranularity,
    http::{AuthScheme, Endpoint, HttpClient, ServiceBinding, TransportPolicy, VendorProfile},
    openai::{OpenAiChat, WIRE_CHAT},
};
use serde::Deserialize;
use thiserror::Error;
use url::{Host, Url};

use evidence::Selection;

/// Owner configuration. This slice implements one native wire, independent of
/// deployment identity. A credential reference is not the credential itself.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProviderConfig {
    provider: ProviderId,
    model: ModelId,
    base_url: Url,
    route: String,
    credential_env: CredentialVariable,
    selection: Selection,
}

#[derive(Deserialize)]
#[serde(try_from = "String")]
struct CredentialVariable(String);

impl TryFrom<String> for CredentialVariable {
    type Error = &'static str;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        let suffix = name.strip_prefix("NORTH_PROVIDER_").unwrap_or_default();
        if suffix.is_empty()
            || name.len() > 128
            || !suffix
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err("invalid provider credential reference");
        }
        Ok(Self(name))
    }
}

impl ProviderConfig {
    /// Stable identity of an approved route and evidence selection, not the
    /// secret, credential variable or registry's filesystem location.
    pub(crate) fn binding_fingerprint(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        let mut field = |bytes: &[u8]| {
            hash.update((bytes.len() as u128).to_be_bytes());
            hash.update(bytes);
        };
        field(b"north/text-binding/v1");
        field(self.provider.as_str().as_bytes());
        field(self.model.as_str().as_bytes());
        field(WIRE_CHAT.as_bytes());
        field(self.base_url.as_str().trim_end_matches('/').as_bytes());
        field(self.route.as_bytes());
        self.selection.fingerprint(field);
        hash.finalize().into()
    }
}

/// A validated, reusable binding. No secrets or provider bodies in diagnostics.
pub(crate) struct Provider {
    model: OpenAiChat,
}

/// Errors retain sources locally. Only the redacted category may escape to a peer.
#[derive(Error)]
pub(crate) enum ProviderError {
    #[error("invalid provider configuration")]
    Configuration,
    #[error("provider credential unavailable")]
    Credential,
    #[error("registry binding rejected: {0}")]
    Evidence(#[from] evidence::EvidenceError),
    #[error("SDK rejected the binding or stream")]
    Sdk(#[source] Box<norte::Error>),
    #[error("provider observation failed")]
    Observation(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("provider deadline expired")]
    Deadline,
    #[error("provider exceeded stream budget")]
    Limit,
    #[error("unsupported provider content for text execution")]
    Unsupported,
    #[error("provider did not complete the text stream")]
    Incomplete,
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

/// Evidence available before a terminal result. A usage report is a complete
/// snapshot, never a delta; retain the latest on error or cancellation.
pub(crate) enum ProviderObservation {
    Text(String),
    Usage(north_runtime::Usage),
}

/// Terminal evidence is returned only after the SDK has drained trailing usage.
pub(crate) struct ProviderResult {
    pub(crate) finish: norte::FinishReason,
    pub(crate) usage: north_runtime::Usage,
}

impl Provider {
    /// Blocking composition-time operation before serving. Does not contact
    /// the provider or infer authentication/routing from registry records.
    pub(crate) fn open(config: ProviderConfig) -> Result<Self, ProviderError> {
        check_endpoint(&config.base_url)?;
        if config.route.contains('?') {
            return Err(ProviderError::Configuration);
        }
        config.selection.verify(&config.provider, &config.model)?;
        let key = env::var(config.credential_env.0).map_err(|_| ProviderError::Credential)?;
        if key.trim().is_empty() || key.len() > 8192 || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(ProviderError::Configuration);
        }
        let profile = VendorProfile::builder()
            .provider(config.provider)
            .wire(WIRE_CHAT)
            .base_url(config.base_url)
            .endpoint(Endpoint::Inference, config.route)
            .auth(AuthScheme::bearer(key))
            .build()?;
        let transport = HttpClient::with_policy(TransportPolicy::without_retries())?;
        let binding = ServiceBinding::builder(profile)
            .transport(Arc::new(transport))
            .build()?
            .bind_model(config.model)?;
        let capabilities = GenerationCapabilities::builder()
            .input(Modality::Text)
            .output(Modality::Text)
            .streaming(StreamingGranularity::Delta)
            .build()?;
        Ok(Self {
            model: OpenAiChat::new(binding, capabilities)?,
        })
    }

    /// Called once per admitted effect. A dropped future cancels SDK consumption,
    /// not necessarily upstream execution. Deltas require a bounded nonblocking sink.
    pub(crate) async fn infer<Fut>(
        &self,
        prompt: &str,
        on_delta: impl FnMut(ProviderObservation) -> Fut + Send,
    ) -> Result<ProviderResult, ProviderError>
    where
        Fut: Future<Output = Result<(), ProviderError>> + Send,
    {
        stream::consume(&self.model, prompt, on_delta).await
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
mod tests;
