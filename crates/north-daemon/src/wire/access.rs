//! Single configured owner. RAEP validates attachments; host checks membership.

use super::{Host, WireError};
use raep_http::auth::AuthError;
use raep_ports::{Authentication, Authenticator, Authorization, Authorizer, BoxFuture, ScopeCheck};
use raep_types::{Principal, ResourceRef, Scope, StandardScope};
use std::{convert::Infallible, sync::Arc};
use subtle::ConstantTimeEq;

#[derive(Clone)]
pub(super) struct Access {
    bearer: Arc<str>,
    host: Arc<Host>,
}

impl Access {
    pub(super) fn new(bearer: String, host: Arc<Host>) -> Result<Self, WireError> {
        if !(32..=256).contains(&bearer.len()) || !bearer.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(WireError::InvalidEndpoint);
        }
        Ok(Self {
            bearer: bearer.into(),
            host,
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
            (Scope::Standard(StandardScope::Control), ResourceRef::Agent(id)) => {
                id == &self.host.agent
            }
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
            if !self.host.accepting()
                || !bool::from(self.bearer.as_bytes().ct_eq(credential.as_bytes()))
            {
                return Err(AuthError::Invalid);
            }
            Ok(Authentication {
                principal: self.host.principal.clone(),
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
                if self.host.accepting() && principal == &self.host.principal && self.permits(check)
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
