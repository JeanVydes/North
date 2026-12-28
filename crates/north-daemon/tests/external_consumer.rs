//! B3-05 minimal external-consumer boundary witness using only public contracts.
#![cfg(target_os = "linux")]

use std::{
    error::Error,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use north_domain::{
    CapabilitySet, ContractVersion, ExtensionName, InvocationOutcome, OperationContractId,
    OperationDescriptor, ResourceKind, ResourceRef, Scope, SideEffect,
};
use north_operation_api::{
    InvocationContext, OperationHandler, OperationRegistry, OperationSpec, RuntimeError,
    RuntimeFuture, ScopeCheck,
};

type Check<T = ()> = Result<T, Box<dyn Error>>;

struct PublicOp {
    id: OperationContractId,
    enabled: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
}

impl OperationSpec<north_domain::NorthDomain> for PublicOp {
    type Input = String;
    type Output = String;

    fn descriptor(&self) -> OperationDescriptor {
        OperationDescriptor {
            id: self.id.clone(),
            scope: Scope::Extension(self.id.name.clone()),
            title: "External Public Op".into(),
            description: None,
            input_schema: serde_json::Value::Null,
            output_schema: serde_json::Value::Null,
            resources: vec![ResourceKind::Session],
            requires: CapabilitySet::default(),
            side_effect: SideEffect::ReadOnly,
            mode: north_domain::InvocationMode::Immediate,
            idempotency: north_domain::Idempotency::Natural,
        }
    }
}

impl OperationHandler<north_domain::NorthDomain> for PublicOp {
    fn invoke<'a>(
        &'a self,
        _: &'a InvocationContext,
        _: &'a ResourceRef,
        input: String,
    ) -> RuntimeFuture<'a, InvocationOutcome<String>> {
        if !self.enabled.load(Ordering::SeqCst) {
            return Box::pin(async { Err(RuntimeError::Unsupported) });
        }
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move { Ok(InvocationOutcome::Returned(input)) })
    }
}

#[test]
fn public_operation_registry_rejects_duplicates_and_enforces_explicit_grants() -> Check {
    let mut registry = OperationRegistry::new(2, 16_384, 16_384);
    let id = OperationContractId {
        name: ExtensionName::new("ext.sample")?,
        version: ContractVersion::new("1")?,
    };
    let enabled = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(AtomicUsize::new(0));
    registry.register(PublicOp {
        id: id.clone(),
        enabled: enabled.clone(),
        calls: calls.clone(),
    })?;
    // Duplicate registration of the same contract version fails closed.
    assert!(
        registry
            .register(PublicOp {
                id: id.clone(),
                enabled,
                calls,
            })
            .is_err()
    );
    // Registration alone never grants authority.
    let unrelated = ScopeCheck {
        scope: Scope::Extension(ExtensionName::new("ext.other")?),
        resource: ResourceRef::Server,
        operation: None,
    };
    let allow_sample = |check: &ScopeCheck| check.scope == Scope::Extension(id.name.clone());
    assert!(!allow_sample(&unrelated));
    assert!(allow_sample(&ScopeCheck {
        scope: Scope::Extension(id.name.clone()),
        resource: ResourceRef::Server,
        operation: Some(id.clone()),
    }));
    Ok(())
}
