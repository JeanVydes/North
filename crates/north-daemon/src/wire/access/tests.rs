//! Access policy tests.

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

#[test]
fn public_discovery_never_grants_a_session_or_descriptor() -> Result<(), raep_types::IdentifierError>
{
    let mut check = ScopeCheck {
        scope: Scope::Standard(Discover),
        resource: ResourceRef::Server,
        operation: None,
    };
    assert!(public_discovery(&check));
    check.operation = Some(OperationContractId {
        name: ExtensionName::new("north.execution.status")?,
        version: ContractVersion::new("1")?,
    });
    assert!(!public_discovery(&check));
    check.scope = Scope::Standard(Observe);
    check.resource = ResourceRef::Execution(ExecutionId::new("execution")?);
    assert!(!public_discovery(&check));
    check.operation = None;
    check.resource = ResourceRef::Session(SessionId::new("existing")?);
    assert!(!public_discovery(&check));
    check.scope = Scope::Standard(Control);
    check.resource = ResourceRef::Agent(AgentId::new("north")?);
    assert!(!public_discovery(&check));
    check.scope = Scope::Standard(Discover);
    assert!(!public_discovery(&check));
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn locator_secrets_never_become_owner_credentials() {
    use crate::local_service::{BootId, DiscoveryToken};
    let boot = BootId::from_bytes([1; 16]);
    let token = DiscoveryToken::from_bytes([2; 32]);
    let identity = || ProbeIdentity::new(token.clone(), &boot);
    let label = format!(
        "northd/{}+instance.{}",
        env!("CARGO_PKG_VERSION"),
        "01".repeat(16)
    );
    assert_eq!(
        super::super::limits(Some(&identity())).server_version,
        label
    );
    assert!(!label.contains(token.as_str()));
    for collision in [boot.as_str(), token.as_str(), &label] {
        assert!(matches!(
            identity().bind(&Credential::digest(collision)),
            Err(WireError::InvalidEndpoint)
        ));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn probe_is_distinct_even_if_the_owner_uses_the_same_subject()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::local_service::{BootId, DiscoveryToken};
    let token = DiscoveryToken::from_bytes([2; 32]);
    let identity = ProbeIdentity::new(token.clone(), &BootId::from_bytes([1; 16]));
    let secret = "private".repeat(8);
    let owner = Credential::digest(&secret);
    let probe = identity.bind(&owner)?;
    let principal = Principal {
        subject: probe.principal.subject.clone(),
        tenant: None,
    };
    assert_ne!(principal, probe.principal);
    let authenticate = |presented: &str| identify(&owner, &principal, Some(&probe), presented);
    assert_eq!(authenticate(&secret)?, &principal);
    assert_eq!(authenticate(token.as_str())?, &probe.principal);
    assert_eq!(authenticate(&"03".repeat(32)), Err(AuthError::Invalid));
    assert_eq!(authenticate(""), Err(AuthError::Invalid));
    assert_eq!(
        identify(&owner, &principal, None, token.as_str()),
        Err(AuthError::Invalid)
    );
    assert_eq!(identify(&owner, &principal, None, &secret)?, &principal);
    Ok(())
}
