//! `north.conversations.create`: create one empty conversation.

use super::{Store, blocking_failure, cancelled_failure, check_invocation, store_error, wait};
use crate::{ConversationId, ConversationName, CreateConversation, OperationId};
use north_conversations_contract::{
    CREATE_NAME, CREATE_VERSION, CreateConversationInput, CreateConversationOutput,
    create_input_schema, create_output_schema,
};
use north_operation_api::{
    Idempotency, InvocationOutcome, InvocationView, NorthDomain, OperationContractId,
    OperationDescriptor, OperationSpec, RuntimeFuture, SideEffect, SupervisedWork,
};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

pub(super) struct CreateOperation {
    pub(super) store: Arc<Store>,
    pub(super) id: OperationContractId,
}

impl OperationSpec<NorthDomain> for CreateOperation {
    type Input = CreateConversationInput;
    type Output = CreateConversationOutput;

    fn descriptor(&self) -> OperationDescriptor {
        super::declaration(super::Declaration {
            id: self.id.clone(),
            title: format!("Create a persisted conversation ({CREATE_NAME} {CREATE_VERSION})"),
            description: "Creates one empty conversation with a fresh canonical identity."
                .to_owned(),
            input_schema: create_input_schema(),
            output_schema: create_output_schema(),
            side_effect: SideEffect::Mutating,
            idempotency: Idempotency::RequestId,
        })
    }
}

impl SupervisedWork for CreateOperation {
    fn execute(
        &self,
        invocation: InvocationView,
        cancellation: CancellationToken,
        input: CreateConversationInput,
    ) -> RuntimeFuture<'_, InvocationOutcome<CreateConversationOutput>> {
        Box::pin(async move {
            check_invocation(&invocation)?;
            if cancellation.is_cancelled() {
                return Err(cancelled_failure());
            }
            let name = ConversationName::new(input.name).map_err(|error| store_error(&error))?;
            // Fresh canonical UUIDv7 identities. Exact-retry idempotency is
            // supplied by RAEP's retained admission response for the exact
            // operation key/fingerprint and by North's supervisor replay of
            // the stable invocation key; the handler is not re-run in that
            // window. Once admission retention is lost (for example a
            // volatile restart without a durable RAEP journal), the effect is
            // outside the offered idempotency guarantee and no fabricated
            // time-ordered UUID is derived from the invocation.
            let conversation = ConversationId::generate();
            let operation = OperationId::generate();
            let request = CreateConversation {
                id: conversation,
                operation_id: operation,
                name: name.clone(),
                messages: Vec::new(),
            };
            let store = Arc::clone(&self.store);
            let waiter = wait(Some(&cancellation));
            tokio::task::spawn_blocking(move || store.create(request, &waiter))
                .await
                .map_err(|_| blocking_failure())?
                .map_err(|error| store_error(&error))?;
            Ok(InvocationOutcome::Returned(CreateConversationOutput {
                conversation: conversation.to_string(),
                name: name.as_str().to_owned(),
            }))
        })
    }
}
