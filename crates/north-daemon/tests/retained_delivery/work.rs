use north_operation_api::{
    CapabilitySet, Idempotency, InvocationMode, InvocationOutcome, NorthDomain,
    OperationContractId, OperationDescriptor, ResourceKind, Scope, SideEffect, SupervisedWork,
};
use raep_ports::{OperationSpec, RuntimeFuture};
use schemars::generate::SchemaSettings;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

pub(super) struct Work {
    pub(super) id: OperationContractId,
    pub(super) side_effect: SideEffect,
    pub(super) calls: Arc<AtomicUsize>,
    pub(super) started: Arc<Notify>,
    pub(super) release: Arc<Notify>,
}

impl OperationSpec<NorthDomain> for Work {
    type Input = String;
    type Output = String;
    fn descriptor(&self) -> OperationDescriptor {
        OperationDescriptor {
            id: self.id.clone(),
            title: "Retained fixture".into(),
            scope: Scope::Extension(self.id.name.clone()),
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
            side_effect: self.side_effect,
            mode: InvocationMode::Immediate,
            idempotency: Idempotency::RequestId,
        }
    }
}

impl SupervisedWork for Work {
    fn execute(
        &self,
        _: north_operation_api::InvocationView,
        _: CancellationToken,
        input: String,
    ) -> RuntimeFuture<'_, InvocationOutcome<String>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.started.notify_one();
            self.release.notified().await;
            Ok(InvocationOutcome::Returned(input))
        })
    }
}
