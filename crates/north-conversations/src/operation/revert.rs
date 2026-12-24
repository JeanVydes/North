//! `north.conversations.revert`: publish a reverted prefix as a new
//! segment inside the same conversation.

use super::convert::{boundary_from_wire, item_from_wire, receipt_to_wire, segment_from_wire};
use super::{Store, blocking_failure, cancelled_failure, check_invocation, store_error, wait};
use crate::{
    ContentRevision, ConversationId, MessageRef, OperationId, RevertConversation, SegmentId,
};
use north_conversations_contract::{
    REVERT_NAME, REVERT_VERSION, RevertConversationInput, RevertConversationOutput,
    revert_input_schema, revert_output_schema,
};
use north_operation_api::{
    Idempotency, InvocationOutcome, InvocationView, NorthDomain, OperationContractId,
    OperationDescriptor, OperationSpec, RuntimeFuture, SideEffect, SupervisedWork,
};
use std::{str::FromStr, sync::Arc};
use tokio_util::sync::CancellationToken;

pub(super) struct RevertOperation {
    pub(super) store: Arc<Store>,
    pub(super) id: OperationContractId,
}

impl OperationSpec<NorthDomain> for RevertOperation {
    type Input = RevertConversationInput;
    type Output = RevertConversationOutput;

    fn descriptor(&self) -> OperationDescriptor {
        super::declaration(super::Declaration {
            id: self.id.clone(),
            title: format!("Revert a persisted conversation ({REVERT_NAME} {REVERT_VERSION})"),
            description: "Publishes a predecessor prefix as a new operative segment inside                  the same conversation, preserving all earlier segments."
                .to_owned(),
            input_schema: revert_input_schema(),
            output_schema: revert_output_schema(),
            side_effect: SideEffect::Mutating,
            idempotency: Idempotency::RequestId,
        })
    }
}

impl SupervisedWork for RevertOperation {
    fn execute(
        &self,
        invocation: InvocationView,
        cancellation: CancellationToken,
        input: RevertConversationInput,
    ) -> RuntimeFuture<'_, InvocationOutcome<RevertConversationOutput>> {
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
            let request = RevertConversation {
                operation_id: OperationId::generate(),
                expected: ContentRevision::new(input.expected_content_revision),
                source,
                boundary: boundary_from_wire(input.boundary),
                successor: SegmentId::generate(),
            };
            let store = Arc::clone(&self.store);
            let waiter = wait(Some(&cancellation));
            let receipt = tokio::task::spawn_blocking(move || {
                let Some(mut writer) = store.acquire_writer(conversation, &waiter)? else {
                    return Err(crate::StoreError::NotFound { conversation });
                };
                let result = store.revert(&mut writer, request, &waiter);
                let released = store.release_writer(writer);
                match result {
                    // A commit that already happened is authoritative: a later
                    // release error must not make a committed effect look
                    // unexecuted or trigger a retry.
                    Ok(Some(receipt)) => Ok(receipt),
                    Ok(None) => {
                        released?;
                        Err(crate::StoreError::NotFound { conversation })
                    }
                    Err(error) => Err(error),
                }
            })
            .await
            .map_err(|_| blocking_failure())?
            .map_err(|error| store_error(&error))?;
            Ok(InvocationOutcome::Returned(RevertConversationOutput {
                receipt: receipt_to_wire(&receipt),
            }))
        })
    }
}
