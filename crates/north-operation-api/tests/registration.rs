//! Registration through the public capability and the RAEP registry.

use north_operation_api::{
    Admission, Behavior, CapabilitySet, ContractVersion, ExtensionName, Idempotency,
    InvocationContext, InvocationMode, InvocationOutcome, InvocationView, OperationContractId,
    OperationDescriptor, OperationHandler, OperationRegistrar, OperationSpec, ResourceKind,
    ResourceRef, RuntimeError, RuntimeFuture, Scope, SideEffect, StandardScope,
};
use raep_ports::BoxFuture;
use raep_server::OperationRegistry;
use schemars::generate::SchemaSettings;
use std::any::Any;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

struct DenyAdmission;

impl Admission for DenyAdmission {
    fn admit(
        &self,
        _: InvocationView,
        _: CancellationToken,
        _: BoxFuture<'static, Box<dyn Any + Send>>,
    ) -> BoxFuture<'static, Result<Box<dyn Any + Send>, RuntimeError>> {
        Box::pin(async { Err(RuntimeError::InvalidIdentifier) })
    }
}

struct Query(SideEffect);

impl OperationSpec for Query {
    type Input = String;
    type Output = String;

    fn descriptor(&self) -> OperationDescriptor {
        let schema = SchemaSettings::draft2020_12()
            .into_generator()
            .into_root_schema_for::<String>();
        OperationDescriptor {
            id: OperationContractId {
                name: ExtensionName::new("example.query").unwrap_or_else(|error| panic!("{error}")),
                version: ContractVersion::new("0.1.0").unwrap_or_else(|error| panic!("{error}")),
            },
            title: "Query".into(),
            description: None,
            input_schema: schema.clone().into(),
            output_schema: schema.into(),
            scope: Scope::Standard(StandardScope::Discover),
            resources: vec![ResourceKind::Server],
            requires: CapabilitySet::new(),
            side_effect: self.0,
            mode: InvocationMode::Immediate,
            idempotency: Idempotency::Natural,
        }
    }
}

impl OperationHandler for Query {
    fn invoke<'a>(
        &'a self,
        _: &'a InvocationContext,
        _: &'a ResourceRef,
        input: String,
    ) -> RuntimeFuture<'a, InvocationOutcome<String>> {
        Box::pin(async move { Ok(InvocationOutcome::Returned(input)) })
    }
}

#[test]
fn read_only_registration_rejects_mutations_and_duplicates() {
    let mut registry = OperationRegistry::new(8, 16_384, 16_384);
    let behavior = Behavior::new(Arc::new(DenyAdmission));
    let mut registrar = OperationRegistrar::new(&mut registry, behavior);
    assert!(
        registrar
            .register_read_only(Query(SideEffect::Mutating))
            .is_err()
    );
    assert!(registrar.failed());
    assert!(
        registrar
            .register_read_only(Query(SideEffect::ReadOnly))
            .is_ok()
    );
    assert!(
        registrar
            .register_read_only(Query(SideEffect::ReadOnly))
            .is_err()
    );
}
