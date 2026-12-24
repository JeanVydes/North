//! Registration is staged even when an extension ignores a rejected contribution.

use super::operations::OperationServices;
use async_trait::async_trait;
use north_extension_api::{Extension, ExtensionContext, ExtensionError, ServiceContract};
use north_extension_host::{InstanceRoot, Registration, initialize_all, manifest};
use north_operation_api::{
    CapabilitySet, ContractVersion, ExtensionName, Idempotency, InvocationContext, InvocationMode,
    InvocationOutcome, NorthDomain, OperationContract, OperationDescriptor, OperationError,
    OperationHandler, OperationRegistrar, OperationSource, OperationSpec, ResourceKind,
    ResourceRef, RuntimeFuture, Scope, ScopeCheck, SideEffect,
};
use north_runtime::{Owner, PrincipalId, ScopeId, supervisor::Supervisor};
use north_store_memory::Memory;
use schemars::generate::SchemaSettings;
use std::num::NonZeroUsize;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

type Check = Result<(), Box<dyn std::error::Error>>;

struct Read(ExtensionName, ContractVersion);

impl OperationSpec<NorthDomain> for Read {
    type Input = String;
    type Output = String;

    fn descriptor(&self) -> OperationDescriptor {
        let schema = SchemaSettings::draft2020_12()
            .into_generator()
            .into_root_schema_for::<String>();
        OperationDescriptor {
            id: north_operation_api::OperationContractId {
                name: self.0.clone(),
                version: self.1.clone(),
            },
            title: "Read".into(),
            description: None,
            input_schema: schema.clone().into(),
            output_schema: schema.into(),
            scope: Scope::Extension(self.0.clone()),
            resources: vec![ResourceKind::Session],
            requires: CapabilitySet::new(),
            side_effect: SideEffect::ReadOnly,
            mode: InvocationMode::Immediate,
            idempotency: Idempotency::Natural,
        }
    }
}

impl OperationHandler<NorthDomain> for Read {
    fn invoke<'a>(
        &'a self,
        _: &'a InvocationContext,
        _: &'a ResourceRef,
        input: String,
    ) -> RuntimeFuture<'a, InvocationOutcome<String>> {
        Box::pin(async move { Ok(InvocationOutcome::Returned(input)) })
    }
}

struct Source(&'static str);

impl OperationSource for Source {
    fn register(&self, registrar: &mut OperationRegistrar<'_>) -> Result<(), OperationError> {
        let name = ExtensionName::new(self.0).map_err(|_| OperationError::Unauthorized)?;
        let version = ContractVersion::new("0.1.0").map_err(|_| OperationError::Unauthorized)?;
        registrar.register_read_only(Read(name, version))
    }

    fn authorize(&self, _: &ScopeCheck) -> bool {
        false
    }
}

#[derive(Clone, Copy)]
enum Scenario {
    Valid,
    Duplicate,
    Undeclared,
}

struct Contributor(Scenario);

struct ReadContract;

impl ServiceContract for ReadContract {
    type Service = ();
    const ID: &'static str = "example.read";
    const VERSION: &'static str = "0.1.0";
}

#[async_trait]
impl Extension for Contributor {
    async fn initialize(
        &mut self,
        context: &mut ExtensionContext<'_>,
    ) -> Result<(), ExtensionError> {
        let operations = context.require::<OperationContract>()?;
        match self.0 {
            Scenario::Valid => operations
                .contribute(Arc::new(Source("example.read")))
                .map_err(|_| ExtensionError::message("registration failed"))?,
            Scenario::Duplicate => {
                operations
                    .contribute(Arc::new(Source("example.read")))
                    .map_err(|_| ExtensionError::message("first registration failed"))?;
                if operations
                    .contribute(Arc::new(Source("example.read")))
                    .is_ok()
                {
                    return Err(ExtensionError::message("duplicate accepted"));
                }
            }
            Scenario::Undeclared => {
                if operations
                    .contribute(Arc::new(Source("example.other")))
                    .is_ok()
                {
                    return Err(ExtensionError::message("undeclared operation accepted"));
                }
            }
        }
        context.publish::<ReadContract>(Arc::new(()))?;
        Ok(())
    }

    async fn shutdown(&mut self) -> Result<(), ExtensionError> {
        Ok(())
    }
}

fn valid() -> Box<dyn Extension> {
    Box::new(Contributor(Scenario::Valid))
}
fn duplicate() -> Box<dyn Extension> {
    Box::new(Contributor(Scenario::Duplicate))
}
fn undeclared() -> Box<dyn Extension> {
    Box::new(Contributor(Scenario::Undeclared))
}

async fn exercise(factory: fn() -> Box<dyn Extension>, publish: bool) -> Check {
    let temp = tempfile::tempdir()?;
    let root = InstanceRoot::for_config(&temp.path().join("north.toml"))?;
    root.ensure_layout()?;
    let manifest = manifest::parse(
        br#"
[extension]
id = "example.source"
name = "Source"
version = "0.1.0"
description = "Operation registration fixture"
[compatibility]
extension_api = "0.1.0"
[requires."north.operations.contribute"]
version = "=0.1.0"
cardinality = "exactly-one"
[provides."example.read"]
version = "0.1.0"
"#,
    )?;
    let registration = Registration::new(
        manifest,
        None,
        north_extension_host::ManifestDigest::parse_hex("ab".repeat(32))?,
        factory,
    );
    let owner = Owner::new(PrincipalId::new("owner")?, ScopeId::new("local")?);
    let stop = CancellationToken::new();
    let (supervisor, worker) = Supervisor::start(
        Memory::new(),
        &owner,
        NonZeroUsize::MIN,
        NonZeroUsize::MIN,
        stop.clone(),
    )
    .await?;
    let services = OperationServices::new(
        raep_server::OperationRegistry::new(16, 16_384, 16_384),
        &supervisor,
        &owner,
        stop.clone(),
    )?;
    let running = initialize_all(vec![registration], &root, &services).await?;
    let finished = services.finish(|_| false);
    assert_eq!(finished.is_ok(), publish);
    if let Ok((registry, _)) = finished {
        assert_eq!(registry.descriptors().count(), 1);
    }
    running.shutdown().await?;
    stop.cancel();
    worker.await??;
    Ok(())
}

#[tokio::test]
async fn valid_registration_is_published() -> Check {
    exercise(valid, true).await
}

#[tokio::test]
async fn duplicate_registration_poison_prevents_publication() -> Check {
    exercise(duplicate, false).await
}

#[tokio::test]
async fn undeclared_registration_poison_prevents_publication() -> Check {
    exercise(undeclared, false).await
}
