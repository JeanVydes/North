//! Operator-owned egress and credential scope; registry knowledge grants neither.
//!
//! Precedence, property by property:
//! - An explicit operator service base URL takes precedence over ICR evidence;
//!   the deployment must independently authorize that effective service.
//! - A deliberate transport relocation (gateway, private endpoint, witness) is the
//!   separate `proxy` grant and keeps the evidenced identity.
//! - The authentication mechanism is operator configuration: ICR carries no
//!   credentials and Norte SDK only defines the requirement/scheme contracts.
//!   This host admits no authentication, Bearer, and key-bearing headers; every
//!   other native mechanism is rejected before a request exists.
//! - Credential material comes from one named environment variable and never
//!   from the registry, the wire name or the provider name.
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
    credential_env: Option<CredentialVariable>,
    /// Cache mechanisms this deployment authorizes for host-marked boundaries.
    /// Technical capability alone never grants them; absent means none.
    #[serde(default)]
    pub(super) cache: Vec<norte::CacheMechanism>,
}

impl Deployment {
    /// Cache mechanisms authorized by this deployment grant.
    pub(super) fn cache_grant(&self) -> std::collections::BTreeSet<norte::CacheMechanism> {
        self.cache.iter().copied().collect()
    }

    /// The service identity this deployment authorizes.
    pub(super) fn service(&self) -> &Url {
        &self.service
    }

    /// Compare the evidence to the operator's grant before resolving a secret reference.
    pub(super) fn destination(&self, evidenced: &Url) -> Result<&Url, ProviderError> {
        check_endpoint(&self.service)?;
        if !same_service(evidenced, &self.service) {
            return Err(ProviderError::Deployment);
        }
        let destination = self.proxy.as_ref().unwrap_or(&self.service);
        check_endpoint(destination)?;
        self.check_scheme()?;
        Ok(destination)
    }

    /// The host admits the mechanisms it can materialize and rejects the rest.
    /// Header names are the service contract's, not a naming convention here:
    /// Norte validates the name when the request is built.
    fn check_scheme(&self) -> Result<(), ProviderError> {
        match (&self.authentication, &self.credential_env) {
            (AuthRequirement::None, None)
            | (AuthRequirement::Bearer | AuthRequirement::Header { .. }, Some(_)) => Ok(()),
            (AuthRequirement::Bearer | AuthRequirement::Header { .. }, None)
            | (AuthRequirement::None, Some(_)) => Err(ProviderError::Configuration),
            _ => Err(ProviderError::Authentication),
        }
    }

    pub(super) fn credential(&self) -> Result<AuthScheme, ProviderError> {
        self.check_scheme()?;
        match &self.authentication {
            AuthRequirement::None => Ok(AuthScheme::None),
            AuthRequirement::Bearer | AuthRequirement::Header { .. } => {
                let reference = self
                    .credential_env
                    .as_ref()
                    .ok_or(ProviderError::Configuration)?;
                let key = env::var(&reference.0).map_err(|_| ProviderError::Credential)?;
                if key.is_empty() || key.len() > 8192 || !key.bytes().all(|b| b.is_ascii_graphic())
                {
                    return Err(ProviderError::Credential);
                }
                match &self.authentication {
                    AuthRequirement::Bearer => Ok(AuthScheme::bearer(key)),
                    AuthRequirement::Header { name } => Ok(AuthScheme::header(name.as_str(), key)),
                    AuthRequirement::None => Ok(AuthScheme::None),
                    _ => Err(ProviderError::Authentication),
                }
            }
            _ => Err(ProviderError::Authentication),
        }
    }
}

/// The same service may be written with or without a trailing slash.
fn same_service(evidenced: &Url, committed: &Url) -> bool {
    evidenced.as_str().trim_end_matches('/') == committed.as_str().trim_end_matches('/')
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
        let provider = name.strip_suffix("_API_KEY").unwrap_or_default();
        if !provider.starts_with(|c: char| c.is_ascii_uppercase())
            || name.len() > 128
            || !provider
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err("invalid provider credential reference");
        }
        Ok(Self(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_references_are_not_arbitrary_environment_access() {
        for name in [
            "PATH",
            "_API_KEY",
            "1X_API_KEY",
            "bad_API_KEY",
            "X_API_KEY\n",
            "A-B_API_KEY",
            "É_API_KEY",
            "NORTH_PROVIDER_KEY",
        ] {
            assert!(CredentialVariable::try_from(name.to_owned()).is_err());
        }
        for name in [
            "OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
            "GEMINI_API_KEY",
            "SUBQ_API_KEY",
            "OPENROUTER_API_KEY",
            "DEEPSEEK_API_KEY",
            "EXAMPLE_9_API_KEY",
        ] {
            assert!(CredentialVariable::try_from(name.to_owned()).is_ok());
        }
        assert!(CredentialVariable::try_from(format!("{}_API_KEY", "A".repeat(120))).is_ok());
        assert!(CredentialVariable::try_from(format!("{}_API_KEY", "A".repeat(121))).is_err());
    }
}
