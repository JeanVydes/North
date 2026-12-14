//! One owner and an optional per-boot public-discovery credential. RAEP
//! owns attachment validation; discovery grants no session or operation.

use super::{Host, WireError};
use raep_http::auth::AuthError;
use raep_ports::{
    AgentDiscovery, Authentication, Authenticator, Authorization, Authorizer, BoxFuture,
    RuntimeError, RuntimeFuture, ScopeCheck,
};
use raep_types::{
    AgentDescriptor, AgentId, OperationContractId, Principal, ResourceRef, Scope, StandardScope,
    SubjectId, TenantId,
};
use sha2::{Digest, Sha256};
use std::{convert::Infallible, sync::Arc};
use subtle::ConstantTimeEq;

#[derive(Clone)]
struct Credential([u8; 32]);

impl Credential {
    fn digest(value: &str) -> Self {
        Self(Sha256::digest(value.as_bytes()).into())
    }

    fn matches(&self, other: &Self) -> bool {
        bool::from(self.0.ct_eq(&other.0))
    }
}

/// Input to the optional local status binding. Only the public boot label is
/// advertised. This object intentionally has no debug or serialization support.
pub(crate) struct ProbeIdentity {
    token: Credential,
    boot: Credential,
    server_version: String,
}

impl ProbeIdentity {
    #[cfg(target_os = "linux")]
    pub(crate) fn new(
        token: crate::local_service::DiscoveryToken,
        boot: &crate::local_service::BootId,
    ) -> Self {
        let identity = Self {
            token: Credential::digest(token.as_str()),
            boot: Credential::digest(boot.as_str()),
            server_version: boot.server_version(),
        };
        drop(token);
        identity
    }

    pub(super) fn server_version(&self) -> &str {
        &self.server_version
    }

    fn bind(self, owner: &Credential) -> Result<Probe, WireError> {
        if owner.matches(&self.token)
            || owner.matches(&self.boot)
            || owner.matches(&Credential::digest(&self.server_version))
        {
            return Err(WireError::InvalidEndpoint);
        }
        Ok(Probe {
            credential: self.token,
            principal: Principal {
                subject: SubjectId::new("north-status").map_err(|_| WireError::InvalidEndpoint)?,
                // Owner identities never carry a tenant, even with the same subject.
                tenant: Some(TenantId::new("north-local").map_err(|_| WireError::InvalidEndpoint)?),
            },
        })
    }
}

#[derive(Clone)]
struct Probe {
    credential: Credential,
    principal: Principal,
}

#[derive(Clone)]
pub(super) struct Access {
    owner: Credential,
    probe: Option<Probe>,
    host: Arc<Host>,
    status: OperationContractId,
}

impl Access {
    pub(super) fn new(
        bearer: &str,
        host: Arc<Host>,
        status: OperationContractId,
        probe: Option<ProbeIdentity>,
    ) -> Result<Self, WireError> {
        if !(32..=256).contains(&bearer.len()) || !bearer.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(WireError::InvalidEndpoint);
        }
        let owner = Credential::digest(bearer);
        let probe = probe.map(|id| id.bind(&owner)).transpose()?;
        if probe
            .as_ref()
            .is_some_and(|p| p.principal == host.principal)
        {
            return Err(WireError::InvalidEndpoint);
        }
        Ok(Self {
            owner,
            probe,
            host,
            status,
        })
    }

    fn is_probe(&self, principal: &Principal) -> bool {
        self.probe
            .as_ref()
            .is_some_and(|p| principal == &p.principal)
    }
}

// The principal has already been authenticated. Only unqualified discovery
// on the server is public. Every operation descriptor needs a separate grant.
fn public_discovery(check: &ScopeCheck) -> bool {
    matches!(
        check,
        ScopeCheck {
            scope: Scope::Standard(StandardScope::Discover),
            resource: ResourceRef::Server,
            operation: None,
        }
    )
}

// A status check must never fall through to a standard action (or vice versa).
fn permits(agent: &AgentId, status: &OperationContractId, check: &ScopeCheck) -> bool {
    use StandardScope::{Control, Discover, Interact, Observe};
    let Scope::Standard(scope) = &check.scope else {
        return false;
    };
    match (scope, &check.resource, &check.operation) {
        (Discover, ResourceRef::Server, Some(contract))
        | (Observe, ResourceRef::Execution(_), Some(contract)) => contract == status,
        (Discover, ResourceRef::Server, None)
        | (Control, ResourceRef::Execution(_), None)
        | (Observe | Interact | Control, ResourceRef::Session(_), None) => true,
        (Control, ResourceRef::Agent(id), None) => id == agent,
        _ => false,
    }
}

fn identify<'a>(
    owner: &Credential,
    principal: &'a Principal,
    probe: Option<&'a Probe>,
    credential: &str,
) -> Result<&'a Principal, AuthError> {
    if !(32..=256).contains(&credential.len()) {
        return Err(AuthError::Invalid);
    }
    let presented = Credential::digest(credential);
    // Compare both fixed-width digests before selecting either principal.
    let is_owner = owner.matches(&presented);
    let matched = probe.filter(|p| p.credential.matches(&presented));
    match (is_owner, matched) {
        (true, None) => Ok(principal),
        (false, Some(p)) => Ok(&p.principal),
        _ => Err(AuthError::Invalid),
    }
}

impl Authenticator for Access {
    type Error = AuthError;

    fn authenticate<'a>(
        &'a self,
        credential: &'a str,
    ) -> BoxFuture<'a, Result<Authentication, Self::Error>> {
        Box::pin(async move {
            let principal = identify(
                &self.owner,
                &self.host.principal,
                self.probe.as_ref(),
                credential,
            )?;
            if !self.host.accepting() {
                return Err(AuthError::Invalid);
            }
            Ok(Authentication {
                principal: principal.clone(),
                expires_at_millis: None,
            })
        })
    }

    fn refresh<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<Authentication, Self::Error>> {
        // RAEP §14 renews WebSocket credentials by reconnecting. This port
        // cannot prove the previous principal, so never switch identity here.
        Box::pin(async { Err(AuthError::Invalid) })
    }
}

impl Authorizer for Access {
    type Error = Infallible;

    fn authorize<'a>(
        &'a self,
        principal: &'a Principal,
        check: &'a ScopeCheck,
    ) -> BoxFuture<'a, Result<Authorization, Self::Error>> {
        Box::pin(async move {
            let allowed = if self.is_probe(principal) {
                self.host.accepting() && public_discovery(check)
            } else {
                self.host.check(principal).is_ok() && permits(&self.host.agent, &self.status, check)
            };
            Ok(if allowed {
                Authorization::Allowed
            } else {
                Authorization::Denied {
                    reason: "scope unavailable".into(),
                }
            })
        })
    }
}

impl AgentDiscovery for Access {
    fn discover<'a>(&'a self, principal: &'a Principal) -> RuntimeFuture<'a, Vec<AgentDescriptor>> {
        Box::pin(async move {
            if !self.host.accepting()
                || (principal != &self.host.principal && !self.is_probe(principal))
            {
                return Err(RuntimeError::NotFound);
            }
            Ok(vec![AgentDescriptor {
                id: self.host.agent.clone(),
                name: "North".into(),
                description: Some("Single text inference".into()),
                resources: vec![],
            }])
        })
    }
}

#[cfg(test)]
mod tests;
