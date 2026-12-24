//! `north.conversations.get`: active information for one conversation.

use super::{Store, blocking_failure, check_context, store_error, wait};
use crate::ConversationId;
use north_conversations_contract::{
    GET_NAME, GET_VERSION, GetConversationInput, GetConversationOutput, get_input_schema,
    get_output_schema,
};
use north_operation_api::{
    Idempotency, InvocationContext, InvocationOutcome, NorthDomain, OperationContractId,
    OperationDescriptor, OperationHandler, OperationSpec, ResourceRef, RuntimeFuture, SideEffect,
};
use std::{str::FromStr, sync::Arc};

pub(super) struct GetOperation {
    pub(super) store: Arc<Store>,
    pub(super) id: OperationContractId,
}

impl OperationSpec<NorthDomain> for GetOperation {
    type Input = GetConversationInput;
    type Output = GetConversationOutput;

    fn descriptor(&self) -> OperationDescriptor {
        super::declaration(super::Declaration {
            id: self.id.clone(),
            title: format!("Get a persisted conversation ({GET_NAME} {GET_VERSION})"),
            description: "Returns active conversation information: effective name,                  revisions and last update time."
                .to_owned(),
            input_schema: get_input_schema(),
            output_schema: get_output_schema(),
            side_effect: SideEffect::ReadOnly,
            idempotency: Idempotency::Natural,
        })
    }
}

impl OperationHandler<NorthDomain> for GetOperation {
    fn invoke<'a>(
        &'a self,
        context: &'a InvocationContext,
        _resource: &'a ResourceRef,
        input: Self::Input,
    ) -> RuntimeFuture<'a, InvocationOutcome<Self::Output>> {
        Box::pin(async move {
            check_context(context)?;
            let conversation = ConversationId::from_str(&input.conversation)
                .map_err(|error| store_error(&error))?;
            let store = Arc::clone(&self.store);
            let waiter = wait(None);
            let info = tokio::task::spawn_blocking(move || store.get(conversation, &waiter))
                .await
                .map_err(|_| blocking_failure())?
                .map_err(|error| store_error(&error))?
                .ok_or_else(|| store_error(&crate::StoreError::NotFound { conversation }))?;
            Ok(InvocationOutcome::Returned(GetConversationOutput {
                conversation: info.metadata.conversation_id.to_string(),
                name: info.metadata.name.as_str().to_owned(),
                revision: info.version.revision.get(),
                content_revision: info.version.content_revision.get(),
                updated_at: info.updated_at.to_string(),
            }))
        })
    }
}
