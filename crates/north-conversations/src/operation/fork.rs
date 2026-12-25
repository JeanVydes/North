//! `north.conversations.fork`: copy a message prefix into a new
//! independent conversation.

use super::convert::{boundary_from_wire, item_from_wire, receipt_to_wire, segment_from_wire};
use super::{Store, blocking_failure, cancelled_failure, check_invocation, store_error, wait};
use crate::{ConversationId, ConversationName, ForkConversation, MessageRef, OperationId};
use north_conversations_contract::{
    FORK_NAME, FORK_VERSION, ForkConversationInput, ForkConversationOutput, fork_input_schema,
    fork_output_schema,
};
use north_operation_api::{
    Idempotency, InvocationOutcome, InvocationView, NorthDomain, OperationContractId,
    OperationDescriptor, OperationSpec, RuntimeFuture, SideEffect, SupervisedWork,
};
use std::{str::FromStr, sync::Arc};
use tokio_util::sync::CancellationToken;

pub(super) struct ForkOperation {
    pub(super) store: Arc<Store>,
    pub(super) id: OperationContractId,
}

impl OperationSpec<NorthDomain> for ForkOperation {
    type Input = ForkConversationInput;
    type Output = ForkConversationOutput;

    fn descriptor(&self) -> OperationDescriptor {
        super::declaration(super::Declaration {
            id: self.id.clone(),
            title: format!("Fork a persisted conversation ({FORK_NAME} {FORK_VERSION})"),
            description: "Creates an independent conversation from a committed message                  prefix; the new conversation receives a fresh canonical identity."
                .to_owned(),
            input_schema: fork_input_schema(),
            output_schema: fork_output_schema(),
            side_effect: SideEffect::Mutating,
            idempotency: Idempotency::RequestId,
        })
    }
}

impl SupervisedWork for ForkOperation {
    fn execute(
        &self,
        invocation: InvocationView,
        cancellation: CancellationToken,
        input: ForkConversationInput,
    ) -> RuntimeFuture<'_, InvocationOutcome<ForkConversationOutput>> {
        Box::pin(async move {
            check_invocation(&invocation)?;
            if cancellation.is_cancelled() {
                return Err(cancelled_failure());
            }
            let conversation = ConversationId::from_str(&input.conversation)
                .map_err(|error| store_error(&error))?;
            let source = MessageRef {
                conversation_id: conversation,
                segment_id: segment_from_wire(&input.segment)?,
                item_id: item_from_wire(&input.item)?,
            };
            // Same identity rule as create: fresh canonical UUIDv7 values;
            // RAEP admission retention and North supervisor replay, not a
            // hash-forged UUID, provide exact-retry idempotency.
            let destination = ConversationId::generate();
            let name = ConversationName::new(input.name).map_err(|error| store_error(&error))?;
            let request = ForkConversation {
                operation_id: OperationId::generate(),
                source,
                boundary: boundary_from_wire(input.boundary),
                destination,
                name,
            };
            let store = Arc::clone(&self.store);
            let waiter = wait(Some(&cancellation));
            let receipt = tokio::task::spawn_blocking(move || store.fork(request, &waiter))
                .await
                .map_err(|_| blocking_failure())?
                .map_err(|error| store_error(&error))?
                .ok_or_else(|| store_error(&crate::StoreError::NotFound { conversation }))?;
            Ok(InvocationOutcome::Returned(ForkConversationOutput {
                conversation: destination.to_string(),
                receipt: receipt_to_wire(&receipt),
            }))
        })
    }
}
