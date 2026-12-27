//! `north.conversations.list`: bounded ordered listing of conversations.

use super::{Store, blocking_failure, check_context, page_limit, store_error, wait};
use crate::{ConversationId, ConversationListing, ConversationQuery};
use north_conversations_contract::{
    ConversationWire, LIST_NAME, LIST_VERSION, ListConversationsInput, ListConversationsOutput,
    list_input_schema, list_output_schema,
};
use north_operation_api::{
    Idempotency, InvocationContext, InvocationOutcome, NorthDomain, OperationContractId,
    OperationDescriptor, OperationHandler, OperationSpec, ResourceRef, RuntimeFuture, SideEffect,
};
use std::{str::FromStr, sync::Arc};

pub(super) struct ListOperation {
    pub(super) store: Arc<Store>,
    pub(super) id: OperationContractId,
}

impl OperationSpec<NorthDomain> for ListOperation {
    type Input = ListConversationsInput;
    type Output = ListConversationsOutput;

    fn descriptor(&self) -> OperationDescriptor {
        super::declaration(super::Declaration {
            id: self.id.clone(),
            title: format!("List persisted conversations ({LIST_NAME} {LIST_VERSION})"),
            description: "Lists conversations in identity order with bounded pagination.                  Unavailable entries are isolated without disclosing their issue."
                .to_owned(),
            input_schema: list_input_schema(),
            output_schema: list_output_schema(),
            side_effect: SideEffect::ReadOnly,
            idempotency: Idempotency::Natural,
        })
    }
}

impl OperationHandler<NorthDomain> for ListOperation {
    fn invoke<'a>(
        &'a self,
        context: &'a InvocationContext,
        _resource: &'a ResourceRef,
        input: Self::Input,
    ) -> RuntimeFuture<'a, InvocationOutcome<Self::Output>> {
        Box::pin(async move {
            check_context(context)?;
            let after = input
                .after
                .as_deref()
                .map(ConversationId::from_str)
                .transpose()
                .map_err(|error| store_error(&error))?;
            let query = ConversationQuery {
                after,
                limit: page_limit(input.limit)?,
            };
            let store = Arc::clone(&self.store);
            let waiter = wait(None);
            let page = tokio::task::spawn_blocking(move || store.list(query, &waiter))
                .await
                .map_err(|_| blocking_failure())?
                .map_err(|error| store_error(&error))?;
            let conversations = page
                .entries
                .into_iter()
                .map(|entry| match entry {
                    ConversationListing::Available(info) => ConversationWire {
                        conversation: info.metadata.conversation_id.to_string(),
                        name: Some(info.metadata.name.as_str().to_owned()),
                        unavailable: false,
                    },
                    ConversationListing::Unavailable { id, .. } => ConversationWire {
                        conversation: id.to_string(),
                        name: None,
                        unavailable: true,
                    },
                })
                .collect();
            Ok(InvocationOutcome::Returned(ListConversationsOutput {
                conversations,
                next: page.next.map(|id| id.to_string()),
            }))
        })
    }
}
