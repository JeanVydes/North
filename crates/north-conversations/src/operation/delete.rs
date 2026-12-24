//! `north.conversations.delete`: delete one conversation by identity.

use super::{Store, blocking_failure, cancelled_failure, check_invocation, store_error, wait};
use crate::{ContentRevision, ConversationId, StoreError};
use north_conversations_contract::{
    DELETE_NAME, DELETE_VERSION, DeleteConversationInput, DeleteConversationOutput,
    delete_input_schema, delete_output_schema,
};
use north_operation_api::{
    Idempotency, InvocationOutcome, InvocationView, NorthDomain, OperationContractId,
    OperationDescriptor, OperationSpec, RuntimeFuture, SideEffect, SupervisedWork,
};
use std::{str::FromStr, sync::Arc};
use tokio_util::sync::CancellationToken;

pub(super) struct DeleteOperation {
    pub(super) store: Arc<Store>,
    pub(super) id: OperationContractId,
}

impl OperationSpec<NorthDomain> for DeleteOperation {
    type Input = DeleteConversationInput;
    type Output = DeleteConversationOutput;

    fn descriptor(&self) -> OperationDescriptor {
        super::declaration(super::Declaration {
            id: self.id.clone(),
            title: format!("Delete a persisted conversation ({DELETE_NAME} {DELETE_VERSION})"),
            description: "Deletes a conversation after checking the caller's expected                  content revision. The identity is never recreated."
                .to_owned(),
            input_schema: delete_input_schema(),
            output_schema: delete_output_schema(),
            side_effect: SideEffect::Mutating,
            idempotency: Idempotency::RequestId,
        })
    }
}

impl SupervisedWork for DeleteOperation {
    fn execute(
        &self,
        invocation: InvocationView,
        cancellation: CancellationToken,
        input: DeleteConversationInput,
    ) -> RuntimeFuture<'_, InvocationOutcome<DeleteConversationOutput>> {
        Box::pin(async move {
            check_invocation(&invocation)?;
            if cancellation.is_cancelled() {
                return Err(cancelled_failure());
            }
            let conversation = ConversationId::from_str(&input.conversation)
                .map_err(|error| store_error(&error))?;
            let expected = ContentRevision::new(input.expected_content_revision);
            let store = Arc::clone(&self.store);
            let waiter = wait(Some(&cancellation));
            tokio::task::spawn_blocking(move || -> Result<(), StoreError> {
                let Some(writer) = store.acquire_writer(conversation, &waiter)? else {
                    return Err(StoreError::NotFound { conversation });
                };
                let info = match store.get(conversation, &waiter) {
                    Ok(Some(info)) => info,
                    Ok(None) => {
                        return crate::release_after(
                            store.as_ref(),
                            writer,
                            Err(StoreError::NotFound { conversation }),
                        );
                    }
                    Err(error) => {
                        return crate::release_after(store.as_ref(), writer, Err(error));
                    }
                };
                if info.version.content_revision != expected {
                    return crate::release_after(
                        store.as_ref(),
                        writer,
                        Err(StoreError::RevisionConflict {
                            expected,
                            actual: info.version.content_revision,
                        }),
                    );
                }
                store.delete(writer, &waiter)
            })
            .await
            .map_err(|_| blocking_failure())?
            .map_err(|error| store_error(&error))?;
            Ok(InvocationOutcome::Returned(DeleteConversationOutput {
                conversation: conversation.to_string(),
            }))
        })
    }
}
