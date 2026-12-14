//! Single configured owner. RAEP validates attachments; host checks membership.

use super::{Host, WireError};
use raep_http::auth::AuthError;
use raep_ports::{Authentication, Authenticator, Authorization, Authorizer, BoxFuture, ScopeCheck};
use raep_types::{AgentId, OperationContractId, Principal, ResourceRef, Scope, StandardScope};
use std::{convert::Infallible, sync::Arc};
use subtle::ConstantTimeEq;

#[derive(Clone)]
pub(super) struct Access {
    bearer: Arc<str>,
    host: Arc<Host>,
    status: OperationContractId,
}

impl Access {
    pub(super) fn new(
        bearer: String,
        host: Arc<Host>,
        status: OperationContractId,
    ) -> Result<Self, WireError> {
        if !(32..=256).contains(&bearer.len()) || !bearer.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(WireError::InvalidEndpoint);
        }
        Ok(Self {
            bearer: bearer.into(),
            host,
            status,
        })
    }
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
                if self.host.check(principal).is_ok()
                    && permits(&self.host.agent, &self.status, check)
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

#[cfg(test)]
mod tests {
    use super::*;
    use raep_types::{
        ContractVersion, ExecutionId, ExtensionName, SessionId,
        StandardScope::{Control, Discover, Observe},
    };

    #[test]
    fn status_grants_are_exact_and_cannot_implicitly_grant_a_standard_action()
    -> Result<(), raep_types::IdentifierError> {
        let agent = AgentId::new("north")?;
        let status = OperationContractId {
            name: ExtensionName::new("north.execution.status")?,
            version: ContractVersion::new("1")?,
        };
        let allowed = |scope, resource, operation| {
            permits(
                &agent,
                &status,
                &ScopeCheck {
                    scope: Scope::Standard(scope),
                    resource,
                    operation,
                },
            )
        };
        let execution = ResourceRef::Execution(ExecutionId::new("one")?);
        let session = ResourceRef::Session(SessionId::new("one")?);
        let exact = Some(status.clone());
        assert!(allowed(Discover, ResourceRef::Server, exact.clone()));
        assert!(allowed(Observe, execution.clone(), exact.clone()));
        assert!(!allowed(Control, execution.clone(), exact.clone()));
        assert!(!allowed(Observe, session, exact.clone()));
        assert!(!allowed(Discover, execution.clone(), exact));
        assert!(!allowed(Observe, execution.clone(), None));
        let mut wrong = status.clone();
        wrong.version = ContractVersion::new("2")?;
        assert!(!allowed(Discover, ResourceRef::Server, Some(wrong.clone())));
        assert!(!allowed(Observe, execution, Some(wrong)));
        Ok(())
    }
}
