//! `north.conversations.resolve`: resolve one historical message reference.

use super::convert::{entry_to_wire, item_from_wire, segment_from_wire};
use super::{Store, blocking_failure, check_context, store_error, wait};
use crate::{ConversationId, MessageRef};
use north_conversations_contract::{
    RESOLVE_NAME, RESOLVE_VERSION, ResolveConversationInput, ResolveConversationOutput,
    resolve_input_schema, resolve_output_schema,
};
use north_operation_api::{
    Idempotency, InvocationContext, InvocationOutcome, NorthDomain, OperationContractId,
    OperationDescriptor, OperationHandler, OperationSpec, ResourceRef, RuntimeFuture, SideEffect,
};
use std::{str::FromStr, sync::Arc};

pub(super) struct ResolveOperation {
    pub(super) store: Arc<Store>,
    pub(super) id: OperationContractId,
}

impl OperationSpec<NorthDomain> for ResolveOperation {
    type Input = ResolveConversationInput;
    type Output = ResolveConversationOutput;

    fn descriptor(&self) -> OperationDescriptor {
        super::declaration(super::Declaration {
            id: self.id.clone(),
            title: format!("Resolve a conversation entry ({RESOLVE_NAME} {RESOLVE_VERSION})"),
            description: "Resolves one historical message reference to its complete native                  Norte message, or null when the reference is absent."
                .to_owned(),
            input_schema: resolve_input_schema(),
            output_schema: resolve_output_schema(),
            side_effect: SideEffect::ReadOnly,
            idempotency: Idempotency::Natural,
        })
    }
}

impl OperationHandler<NorthDomain> for ResolveOperation {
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
            let reference = MessageRef {
                conversation_id: conversation,
                segment_id: segment_from_wire(&input.segment)?,
                item_id: item_from_wire(&input.item)?,
            };
            let store = Arc::clone(&self.store);
            let waiter = wait(None);
            let entry = tokio::task::spawn_blocking(move || store.resolve(reference, &waiter))
                .await
                .map_err(|_| blocking_failure())?
                .map_err(|error| store_error(&error))?;
            let entry = entry.as_ref().map(entry_to_wire);
            Ok(InvocationOutcome::Returned(ResolveConversationOutput {
                entry,
            }))
        })
    }
}
