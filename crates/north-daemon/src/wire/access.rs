//! Single configured owner. RAEP validates attachments; host checks membership.

use super::WireError;
use raep_http::auth::AuthError;
use raep_ports::{Authentication, Authenticator, Authorization, Authorizer, BoxFuture, ScopeCheck};
use raep_types::{AgentId, Principal, ResourceRef, Scope, StandardScope};
use std::{
    convert::Infallible,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use subtle::ConstantTimeEq;

#[derive(Clone)]
pub(super) struct Access {
    bearer: Arc<str>,
    agent: AgentId,
    principal: Principal,
    stopping: Arc<AtomicBool>,
}

impl Access {
    pub(super) fn new(
        bearer: String,
        agent: AgentId,
        principal: Principal,
        stopping: Arc<AtomicBool>,
    ) -> Result<Self, WireError> {
        if !(32..=256).contains(&bearer.len()) || !bearer.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(WireError::InvalidEndpoint);
        }
        Ok(Self {
            bearer: bearer.into(),
            agent,
            principal,
            stopping,
        })
    }

    fn permits(&self, check: &ScopeCheck) -> bool {
        if check.operation.is_some() {
            return false;
        }
        match (&check.scope, &check.resource) {
            (Scope::Standard(StandardScope::Discover), ResourceRef::Server)
            | (Scope::Standard(StandardScope::Control), ResourceRef::Execution(_))
            | (
                Scope::Standard(
                    StandardScope::Observe | StandardScope::Interact | StandardScope::Control,
                ),
                ResourceRef::Session(_),
            ) => true,
            (Scope::Standard(StandardScope::Control), ResourceRef::Agent(id)) => id == &self.agent,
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
            if self.stopping.load(Ordering::Acquire)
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

impl Authorizer for Access {
    type Error = Infallible;

    fn authorize<'a>(
        &'a self,
        principal: &'a Principal,
        check: &'a ScopeCheck,
    ) -> BoxFuture<'a, Result<Authorization, Self::Error>> {
        Box::pin(async move {
            Ok(
                if !self.stopping.load(Ordering::Acquire)
                    && principal == &self.principal
                    && self.permits(check)
                {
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
