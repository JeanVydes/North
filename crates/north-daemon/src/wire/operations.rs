//! One read-only projection of the stored execution, not a protocol replay cursor.
//! RAEP binds the attachment and execution before dispatch. The store checks the
//! owner and open session again in the same read as the returned snapshot.

use super::{
    Host, WireError,
    host::{execution_id, failure},
};
use dto::{CommitNumber, Status, StatusRequest, StatusState, TokenCount};
use north_runtime::{Outcome, Snapshot, State};
use raep_ports::{InvocationContext, OperationHandler, OperationSpec, RuntimeError, RuntimeFuture};
use raep_server::OperationRegistry;
use raep_types::{
    CapabilitySet, ContractVersion, ExtensionName, Idempotency, InvocationMode, InvocationOutcome,
    OperationContractId, OperationDescriptor, ResourceKind, ResourceRef, Scope, SideEffect,
    StandardScope,
};
use schemars::{generate::SchemaSettings, schema_for};
use std::sync::Arc;

#[cfg(test)]
mod tests;

pub(super) fn register(
    host: Arc<Host>,
) -> Result<(OperationRegistry, OperationContractId), WireError> {
    let id = OperationContractId {
        name: ExtensionName::new("north.execution.status")?,
        version: ContractVersion::new("1")?,
    };
    let mut registry = OperationRegistry::new(1, 16_384, 1024);
    registry.register(ExecutionStatus {
        host,
        id: id.clone(),
    })?;
    Ok((registry, id))
}

struct ExecutionStatus {
    host: Arc<Host>,
    id: OperationContractId,
}

impl OperationSpec for ExecutionStatus {
    type Input = StatusRequest;
    type Output = Status;

    fn descriptor(&self) -> OperationDescriptor {
        OperationDescriptor {
            id: self.id.clone(),
            scope: Scope::Standard(StandardScope::Observe),
            title: "Execution status".into(),
            description: Some(
                "Read the latest committed state. Use a new invocation for a fresh snapshot; \
                 a retained receipt can replay an earlier result. Null token counts are unknown."
                    .into(),
            ),
            // Typed registration regenerates both schemas in the proper codec direction.
            input_schema: schema_for!(Self::Input).into(),
            output_schema: SchemaSettings::draft2020_12()
                .for_serialize()
                .into_generator()
                .into_root_schema_for::<Self::Output>()
                .into(),
            resources: vec![ResourceKind::Execution],
            requires: CapabilitySet::new(),
            side_effect: SideEffect::ReadOnly,
            mode: InvocationMode::Immediate,
            idempotency: Idempotency::None,
        }
    }
}

impl OperationHandler for ExecutionStatus {
    fn invoke<'a>(
        &'a self,
        context: &'a InvocationContext,
        resource: &'a ResourceRef,
        _: StatusRequest,
    ) -> RuntimeFuture<'a, InvocationOutcome<Status>> {
        Box::pin(async move {
            self.host.check(context.principal())?;
            let ResourceRef::Execution(id) = resource else {
                return Err(RuntimeError::NotFound);
            };
            if context.key().resource() != resource {
                return Err(RuntimeError::NotFound);
            }
            let snapshot = self
                .host
                .supervisor
                .open_session_snapshot(&self.host.owner, &execution_id(id)?)
                .await
                .map_err(|error| failure(&error))?;
            self.host.check(context.principal())?;
            Ok(InvocationOutcome::Returned(Status::from(snapshot)))
        })
    }
}

// JsonSchema expands into sibling impls; item attributes cannot cover those
// impls. Keep this exception confined to these data declarations, never logic.
#[expect(
    clippy::disallowed_types,
    clippy::disallowed_methods,
    clippy::disallowed_macros,
    reason = "schemars 1.2.3 builds schema metadata with serde_json internally"
)]
mod dto {
    use schemars::JsonSchema;
    use serde::{Deserialize, Serialize};

    /// The sole target is the authenticated RAEP resource, never an input field.
    #[derive(Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub(super) struct StatusRequest {}

    #[derive(Serialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub(super) struct Status {
        pub(super) state: StatusState,
        /// Host commit number, unrelated to RAEP stream positions.
        pub(super) revision: CommitNumber,
        pub(super) input_tokens: Option<TokenCount>,
        pub(super) output_tokens: Option<TokenCount>,
    }

    #[derive(Serialize, JsonSchema)]
    #[serde(transparent)]
    pub(super) struct CommitNumber(pub(super) u64);

    #[derive(Serialize, JsonSchema)]
    #[serde(transparent)]
    pub(super) struct TokenCount(pub(super) u64);

    #[derive(Serialize, JsonSchema)]
    #[serde(rename_all = "snake_case")]
    pub(super) enum StatusState {
        Admitted,
        Active,
        Cancelling,
        Completed,
        Failed,
        Cancelled,
        Indeterminate,
    }
}

impl From<Snapshot> for Status {
    fn from(snapshot: Snapshot) -> Self {
        let state = match snapshot.state() {
            State::Admitted => StatusState::Admitted,
            State::Active => StatusState::Active,
            State::Cancelling => StatusState::Cancelling,
            State::Terminal(Outcome::Completed) => StatusState::Completed,
            State::Terminal(Outcome::Failed) => StatusState::Failed,
            State::Terminal(Outcome::Cancelled) => StatusState::Cancelled,
            State::Terminal(Outcome::Indeterminate) => StatusState::Indeterminate,
        };
        Self {
            state,
            revision: CommitNumber(snapshot.revision().get()),
            input_tokens: snapshot.usage().input().map(TokenCount),
            output_tokens: snapshot.usage().output().map(TokenCount),
        }
    }
}
