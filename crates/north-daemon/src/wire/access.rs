//! Single configured owner. RAEP validates attachments; host checks membership.

use super::{OperationGate, WireError};
use north_domain::NorthResource;
use north_operation_api::{ResourceRef, ScopeCheck};
use raep_http::auth::AuthError;
use raep_ports::{Authentication, Authenticator, Authorization, Authorizer, BoxFuture};
use raep_types::{Principal, Scope, StandardScope};
use std::{convert::Infallible, sync::Arc};
use subtle::ConstantTimeEq;

#[derive(Clone)]
pub(super) struct Access {
    bearer: Arc<str>,
    agents: Arc<dyn north_agents::AgentRegistry>,
    principal: Principal,
    gate: Arc<OperationGate>,
    permits_operation: Arc<dyn Fn(&ScopeCheck) -> bool + Send + Sync>,
}

impl Access {
    pub(super) fn new(
        bearer: String,
        agents: Arc<dyn north_agents::AgentRegistry>,
        principal: Principal,
        gate: Arc<OperationGate>,
        permits: impl Fn(&ScopeCheck) -> bool + Send + Sync + 'static,
    ) -> Result<Self, WireError> {
        if !(32..=256).contains(&bearer.len()) || !bearer.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(WireError::InvalidEndpoint);
        }
        Ok(Self {
            bearer: bearer.into(),
            agents,
            principal,
            gate,
            permits_operation: Arc::new(permits),
        })
    }

    fn permits(&self, check: &ScopeCheck) -> bool {
        if let Some(contract) = &check.operation {
            let supported = match (&check.scope, &check.resource) {
                (Scope::Standard(StandardScope::Discover), ResourceRef::Server) => true,
                (Scope::Extension(scope), ResourceRef::Session(_) | ResourceRef::Server) => {
                    scope == &contract.name
                }
                _ => false,
            };
            return supported && (self.permits_operation)(check);
        }
        match (&check.scope, &check.resource) {
            (Scope::Standard(StandardScope::Discover), ResourceRef::Server)
            | (
                Scope::Standard(StandardScope::Control),
                ResourceRef::Server
                | ResourceRef::Execution(_)
                | ResourceRef::Session(_)
                | ResourceRef::Extension(_),
            )
            | (
                Scope::Standard(StandardScope::Observe | StandardScope::Interact),
                ResourceRef::Session(_),
            ) => true,
            (
                Scope::Standard(StandardScope::Observe | StandardScope::Interact),
                ResourceRef::Extension(ext),
            ) if ext.kind.as_str() == north_domain::ARTIFACT_EXTENSION_NAME => true,
            (
                Scope::Standard(StandardScope::Control),
                ResourceRef::Domain(NorthResource::Agent(id)),
            ) => self.agents.get(id).is_some(),
            _ => false,
        }
    }
}

impl Authenticator for Access {
    type Error = AuthError;

    fn authenticate<'a>(
        &'a self,
        credential: &'a str,
    ) -> BoxFuture<'a, Result<Authentication, Self::Error>> {
        Box::pin(async move {
            if !self.gate.accepting()
                || !bool::from(self.bearer.as_bytes().ct_eq(credential.as_bytes()))
            {
                return Err(AuthError::Invalid);
            }
            Ok(Authentication {
                principal: self.principal.clone(),
                expires_at_millis: None,
            })
        })
    }

    fn refresh<'a>(
        &'a self,
        credential: &'a str,
    ) -> BoxFuture<'a, Result<Authentication, Self::Error>> {
        self.authenticate(credential)
    }
}

impl Authorizer<NorthResource> for Access {
    type Error = Infallible;

    fn authorize<'a>(
        &'a self,
        principal: &'a Principal,
        check: &'a ScopeCheck,
    ) -> BoxFuture<'a, Result<Authorization, Self::Error>> {
        Box::pin(async move {
            Ok(
                if self.gate.accepting() && principal == &self.principal && self.permits(check) {
                    Authorization::Allowed
                } else {
                    Authorization::Denied {
                        reason: "scope unavailable".into(),
                    }
                },
            )
        })
    }
}
