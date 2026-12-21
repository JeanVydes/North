//! Exercise host registration before a composed registry can be published.
use super::*;
use north_operation_api::{
    CapabilitySet, ContractVersion, ExtensionName, Idempotency, InvocationMode,
    OperationDescriptor, OperationHandler, OperationSpec, ResourceKind, ResourceRef, RuntimeFuture,
    Scope, SideEffect,
};
use raep_ports::InvocationContext;
use schemars::generate::SchemaSettings;

struct NoAdmission;

impl north_operation_api::Admission for NoAdmission {
    fn admit(
        &self,
        _: north_operation_api::InvocationView,
        _: CancellationToken,
        _: raep_ports::BoxFuture<'static, Box<dyn std::any::Any + Send>>,
    ) -> raep_ports::BoxFuture<
        'static,
        Result<Box<dyn std::any::Any + Send>, north_operation_api::RuntimeError>,
    > {
        Box::pin(async { Err(north_operation_api::RuntimeError::InvalidIdentifier) })
    }
}

struct Read(ExtensionName, ContractVersion);

impl OperationSpec for Read {
    type Input = String;
    type Output = String;
    fn descriptor(&self) -> OperationDescriptor {
        OperationDescriptor {
            id: OperationContractId {
                name: self.0.clone(),
                version: self.1.clone(),
            },
            title: "Test".into(),
            scope: Scope::Extension(self.0.clone()),
            description: None,
            input_schema: SchemaSettings::draft2020_12()
                .into_generator()
                .into_root_schema_for::<String>()
                .into(),
            output_schema: SchemaSettings::draft2020_12()
                .for_serialize()
                .into_generator()
                .into_root_schema_for::<String>()
                .into(),
            resources: vec![ResourceKind::Session],
            requires: CapabilitySet::new(),
            side_effect: SideEffect::ReadOnly,
            mode: InvocationMode::Immediate,
            idempotency: Idempotency::Natural,
        }
    }
}

impl OperationHandler for Read {
    fn invoke<'a>(
        &'a self,
        _: &'a InvocationContext,
        _: &'a ResourceRef,
        input: String,
    ) -> RuntimeFuture<'a, north_operation_api::InvocationOutcome<String>> {
        Box::pin(async move { Ok(north_operation_api::InvocationOutcome::Returned(input)) })
    }
}

struct Source(Vec<&'static str>);

impl OperationSource for Source {
    fn register(&self, registrar: &mut OperationRegistrar<'_>) -> Result<(), OperationError> {
        for name in &self.0 {
            let name = ExtensionName::new(*name).map_err(|_| OperationError::Unauthorized)?;
            let version =
                ContractVersion::new("0.1.0").map_err(|_| OperationError::Unauthorized)?;
            registrar.register(Read(name, version))?;
        }
        Ok(())
    }
    fn authorize(&self, _: &ScopeCheck) -> bool {
        false
    }
}

fn handle() -> Result<OperationHandle, Box<dyn std::error::Error>> {
    let manifest = north_extension_host::manifest::parse(
        br#"
[extension]
id = "example.source"
name = "Source"
version = "0.1.0"
description = "Test source"
[compatibility]
extension_api = "0.1.0"
[provides."example.read"]
version = "0.1.0"
"#,
    )?;
    Ok(OperationHandle {
        state: Arc::new(Mutex::new(OperationState {
            registry: Some(OperationRegistry::new(16, 16_384, 16_384)),
            sources: Vec::new(),
            failed: false,
        })),
        behavior: Behavior::new(Arc::new(NoAdmission)),
        revoked: CancellationToken::new(),
        manifest,
    })
}

#[test]
fn duplicate_contributions_poison_composition() -> Result<(), Box<dyn std::error::Error>> {
    let handle = handle()?;
    handle.contribute(Arc::new(Source(vec!["example.read"])))?;
    assert!(
        handle
            .contribute(Arc::new(Source(vec!["example.read"])))
            .is_err()
    );
    let state = handle.state.lock().map_err(|_| "poisoned")?;
    assert!(state.failed);
    assert_eq!(state.sources.len(), 1);
    Ok(())
}

#[test]
fn undeclared_and_multiple_operations_poison_composition() -> Result<(), Box<dyn std::error::Error>>
{
    for names in [vec!["example.other"], vec!["example.read", "example.other"]] {
        let handle = handle()?;
        assert!(handle.contribute(Arc::new(Source(names))).is_err());
        let state = handle.state.lock().map_err(|_| "poisoned")?;
        assert!(state.failed);
        assert_eq!(state.sources.len(), 0);
    }
    Ok(())
}

#[test]
fn revoked_or_closed_handles_cannot_register() -> Result<(), Box<dyn std::error::Error>> {
    let handle = handle()?;
    handle.revoked.cancel();
    assert!(
        handle
            .contribute(Arc::new(Source(vec!["example.read"])))
            .is_err()
    );
    let handle = self::handle()?;
    handle.state.lock().map_err(|_| "poisoned")?.registry.take();
    assert!(
        handle
            .contribute(Arc::new(Source(vec!["example.read"])))
            .is_err()
    );
    Ok(())
}
