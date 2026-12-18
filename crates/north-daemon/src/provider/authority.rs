//! Operator-owned egress and credential scope; registry knowledge grants neither.
use super::{ProviderError, check_endpoint};
use norte::http::{AuthRequirement, AuthScheme};
use north_runtime::ScopeId;
use serde::{Deserialize, Deserializer, de::Error as _};
use std::env;
use url::Url;

/// One authorized destination and its accountable, non-secret credential scope.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Deployment {
    /// Independent operator commitment to the service base described by the registry.
    service: Url,
    /// A deliberate proxy deployment. It uses this grant's own credential, not an upstream key.
    proxy: Option<Url>,
    #[serde(deserialize_with = "scope")]
    pub(super) authority: ScopeId,
    pub(super) authentication: AuthRequirement,
    credential_env: CredentialVariable,
}

impl Deployment {
    /// Compare the evidence to the operator's grant before resolving a secret reference.
    pub(super) fn destination(&self, evidenced: &Url) -> Result<&Url, ProviderError> {
        check_endpoint(&self.service)?;
        if evidenced != &self.service {
            return Err(ProviderError::Deployment);
        }
        let destination = self.proxy.as_ref().unwrap_or(&self.service);
        check_endpoint(destination)?;
        self.check_scheme()?;
        Ok(destination)
    }

    fn check_scheme(&self) -> Result<(), ProviderError> {
        match &self.authentication {
            AuthRequirement::Bearer => Ok(()),
            AuthRequirement::Header { name } if credential_header(name.as_str()) => Ok(()),
            _ => Err(ProviderError::Authentication),
        }
    }

    pub(super) fn credential(&self) -> Result<AuthScheme, ProviderError> {
        self.check_scheme()?;
        let key = env::var(&self.credential_env.0).map_err(|_| ProviderError::Credential)?;
        if key.is_empty() || key.len() > 8192 || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(ProviderError::Credential);
        }
        match &self.authentication {
            AuthRequirement::Bearer => Ok(AuthScheme::bearer(key)),
            AuthRequirement::Header { name } => Ok(AuthScheme::header(name.as_str(), key)),
            _ => Err(ProviderError::Authentication),
        }
    }
}

/// Restrict this host's credential headers to key/token slots, not routing or framing fields.
fn credential_header(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name == "api-key"
        || (name.starts_with("x-")
            && !name.starts_with("x-forwarded-")
            && (name.ends_with("-api-key") || name.ends_with("-auth-token")))
}

fn scope<'de, D: Deserializer<'de>>(decoder: D) -> Result<ScopeId, D::Error> {
    ScopeId::new(String::deserialize(decoder)?).map_err(D::Error::custom)
}

#[derive(Deserialize)]
#[serde(try_from = "String")]
struct CredentialVariable(String);

impl TryFrom<String> for CredentialVariable {
    type Error = &'static str;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        let slot = name.strip_prefix("NORTH_CREDENTIAL_").unwrap_or_default();
        if !slot.starts_with(|c: char| c.is_ascii_uppercase())
            || name.len() > 128
            || !name
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err("invalid operator credential reference");
        }
        Ok(Self(name))
    }
}
