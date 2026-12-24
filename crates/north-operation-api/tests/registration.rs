//! Registration through the public capability and the RAEP registry.

use north_operation_api::{
    Admission, Behavior, CapabilitySet, ContractVersion, ExtensionName, Idempotency,
    InvocationContext, InvocationMode, InvocationOutcome, InvocationView, NorthDomain,
    OperationContractId, OperationDescriptor, OperationHandler, OperationRegistrar,
    OperationRegistry, OperationSpec, ResourceKind, ResourceRef, RuntimeError, RuntimeFuture,
    Scope, SideEffect, StandardScope,
};
use raep_ports::BoxFuture;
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

struct Query {
    effect: SideEffect,
    id: OperationContractId,
}

fn query(effect: SideEffect) -> Result<Query, Box<dyn std::error::Error>> {
    Ok(Query {
        effect,
        id: OperationContractId {
            name: ExtensionName::new("example.query")?,
            version: ContractVersion::new("0.1.0")?,
        },
    })
}

impl OperationSpec<NorthDomain> for Query {
    type Input = String;
    type Output = String;

    fn descriptor(&self) -> OperationDescriptor {
        let schema = SchemaSettings::draft2020_12()
            .into_generator()
            .into_root_schema_for::<String>();
        OperationDescriptor {
            id: self.id.clone(),
            title: "Query".into(),
            description: None,
            input_schema: schema.clone().into(),
            output_schema: schema.into(),
            scope: Scope::Standard(StandardScope::Discover),
            resources: vec![ResourceKind::Server],
            requires: CapabilitySet::new(),
            side_effect: self.effect,
            mode: InvocationMode::Immediate,
            idempotency: Idempotency::Natural,
        }
    }
}

impl OperationHandler<NorthDomain> for Query {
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
fn read_only_registration_rejects_mutations_and_duplicates()
-> Result<(), Box<dyn std::error::Error>> {
    let mut registry = OperationRegistry::new(8, 16_384, 16_384);
    let behavior = Behavior::new(Arc::new(DenyAdmission));
    let mut registrar = OperationRegistrar::new(&mut registry, behavior);
    assert!(
        registrar
            .register_read_only(query(SideEffect::Mutating)?)
            .is_err()
    );
    assert!(registrar.failed());
    assert!(
        registrar
            .register_read_only(query(SideEffect::ReadOnly)?)
            .is_ok()
    );
    assert!(
        registrar
            .register_read_only(query(SideEffect::ReadOnly)?)
            .is_err()
    );
    Ok(())
}
