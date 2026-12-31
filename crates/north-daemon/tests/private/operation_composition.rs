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
    Multiple,
}

struct SourcePair;

impl OperationSource for SourcePair {
    fn register(&self, registrar: &mut OperationRegistrar<'_>) -> Result<(), OperationError> {
        for name in ["example.read", "example.other"] {
            let name = ExtensionName::new(name).map_err(|_| OperationError::Unauthorized)?;
            let version =
                ContractVersion::new("0.1.0").map_err(|_| OperationError::Unauthorized)?;
            registrar.register_read_only(Read(name, version))?;
        }
        Ok(())
    }

    fn authorize(&self, _: &ScopeCheck) -> bool {
        false
    }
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
                // Remote operations are not services: no manifest
                // `provides` declaration is required for them.
                operations
                    .contribute(Arc::new(Source("example.other")))
                    .map_err(|_| ExtensionError::message("undeclared operation rejected"))?;
            }
            Scenario::Multiple => {
                operations
                    .contribute(Arc::new(SourcePair))
                    .map_err(|_| ExtensionError::message("multi-operation rejected"))?;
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
fn multiple() -> Box<dyn Extension> {
    Box::new(Contributor(Scenario::Multiple))
}

async fn exercise(factory: fn() -> Box<dyn Extension>, expected: Option<usize>) -> Check {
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
        Arc::new(NoArtifacts),
        stop.clone(),
        crate::retention::RetentionLimits::default(),
    )?;
    let running = initialize_all(vec![registration], &root, &services).await?;
    let finished = services.finish(|_| false);
    assert_eq!(finished.is_ok(), expected.is_some());
    if let (Ok((registry, _)), Some(count)) = (finished, expected) {
        assert_eq!(registry.descriptors().count(), count);
    }
    running.shutdown().await?;
    stop.cancel();
    worker.await??;
    Ok(())
}

struct NoArtifacts;

#[async_trait]
impl north_operation_api::ArtifactAccess for NoArtifacts {
    async fn read_session_artifact(
        &self,
        _: &raep_types::Principal,
        _: &raep_types::SessionId,
        _: north_domain::ArtifactId,
    ) -> Result<Option<Vec<u8>>, north_operation_api::RuntimeError> {
        Ok(None)
    }
}

#[tokio::test]
async fn valid_registration_is_published() -> Check {
    exercise(valid, Some(1)).await
}

#[tokio::test]
async fn duplicate_registration_poison_prevents_publication() -> Check {
    exercise(duplicate, None).await
}

#[tokio::test]
async fn undeclared_registration_is_published_without_provides() -> Check {
    exercise(undeclared, Some(1)).await
}

#[tokio::test]
async fn multiple_operations_in_one_contribution_are_published() -> Check {
    exercise(multiple, Some(2)).await
}
