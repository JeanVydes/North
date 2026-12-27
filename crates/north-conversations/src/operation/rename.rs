//! `north.conversations.rename`: rename without changing content revision.

use super::convert::receipt_to_wire;
use super::{Store, blocking_failure, cancelled_failure, check_invocation, store_error, wait};
use crate::{ConversationId, ConversationName, OperationId, RenameConversation};
use north_conversations_contract::{
    RENAME_NAME, RENAME_VERSION, RenameConversationInput, RenameConversationOutput,
    rename_input_schema, rename_output_schema,
};
use north_operation_api::{
    Idempotency, InvocationOutcome, InvocationView, NorthDomain, OperationContractId,
    OperationDescriptor, OperationSpec, RuntimeFuture, SideEffect, SupervisedWork,
};
use std::{str::FromStr, sync::Arc};
use tokio_util::sync::CancellationToken;

pub(super) struct RenameOperation {
    pub(super) store: Arc<Store>,
    pub(super) id: OperationContractId,
}

impl OperationSpec<NorthDomain> for RenameOperation {
    type Input = RenameConversationInput;
    type Output = RenameConversationOutput;

    fn descriptor(&self) -> OperationDescriptor {
        super::declaration(super::Declaration {
            id: self.id.clone(),
            title: format!("Rename a persisted conversation ({RENAME_NAME} {RENAME_VERSION})"),
            description: "Renames a conversation; the operative history revision is unchanged."
                .to_owned(),
            input_schema: rename_input_schema(),
            output_schema: rename_output_schema(),
            side_effect: SideEffect::Mutating,
            idempotency: Idempotency::RequestId,
        })
    }
}

impl SupervisedWork for RenameOperation {
    fn execute(
        &self,
        invocation: InvocationView,
        cancellation: CancellationToken,
        input: RenameConversationInput,
    ) -> RuntimeFuture<'_, InvocationOutcome<RenameConversationOutput>> {
        Box::pin(async move {
            check_invocation(&invocation)?;
            if cancellation.is_cancelled() {
                return Err(cancelled_failure());
            }
            let conversation = ConversationId::from_str(&input.conversation)
                .map_err(|error| store_error(&error))?;
            let name = ConversationName::new(input.name).map_err(|error| store_error(&error))?;
            let store = Arc::clone(&self.store);
            let waiter = wait(Some(&cancellation));
            let receipt = tokio::task::spawn_blocking(move || {
                store.rename(
                    conversation,
                    RenameConversation {
                        operation_id: OperationId::generate(),
                        name,
                    },
                    &waiter,
                )
            })
            .await
            .map_err(|_| blocking_failure())?
            .map_err(|error| store_error(&error))?;
            Ok(InvocationOutcome::Returned(RenameConversationOutput {
                receipt: receipt_to_wire(&receipt),
            }))
        })
    }
}
