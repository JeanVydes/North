//! `north.conversations.read`: snapshot-consistent pages of complete
//! native Norte messages. No content is truncated or reduced; if a page
//! cannot include an entry within the complete serialized-response
//! budget, the page ends before it and the caller resumes from `next`
//! with the same snapshot.

use super::convert::{entry_to_wire, snapshot_from_wire, snapshot_to_wire};
use super::{Store, blocking_failure, check_context, page_limit, store_error, wait};
use crate::{
    ConversationId, ConversationSnapshot, ReadRequest, ResourceLimit, Sequence, StoreError,
};
use north_conversations_contract::{
    MAX_READ_BYTES, READ_NAME, READ_VERSION, ReadConversationInput, ReadConversationOutput,
    read_input_schema, read_output_schema,
};
use north_operation_api::{
    Idempotency, InvocationContext, InvocationOutcome, NorthDomain, OperationContractId,
    OperationDescriptor, OperationHandler, OperationSpec, ResourceRef, RuntimeError, RuntimeFuture,
    SideEffect,
};
use std::{io, str::FromStr, sync::Arc};

pub(super) struct ReadOperation {
    pub(super) store: Arc<Store>,
    pub(super) id: OperationContractId,
}

impl OperationSpec<NorthDomain> for ReadOperation {
    type Input = ReadConversationInput;
    type Output = ReadConversationOutput;

    fn descriptor(&self) -> OperationDescriptor {
        super::declaration(super::Declaration {
            id: self.id.clone(),
            title: format!("Read a persisted conversation ({READ_NAME} {READ_VERSION})"),
            description: "Reads one bounded page of committed entries as complete native                  Norte messages. The response carries the exact snapshot descriptor; pass it                  back unchanged to read later pages. Continuity tokens are withheld."
                .to_owned(),
            input_schema: read_input_schema(),
            output_schema: read_output_schema(),
            side_effect: SideEffect::ReadOnly,
            idempotency: Idempotency::Natural,
        })
    }
}

impl OperationHandler<NorthDomain> for ReadOperation {
    fn invoke<'a>(
        &'a self,
        context: &'a InvocationContext,
        _resource: &'a ResourceRef,
        input: Self::Input,
    ) -> RuntimeFuture<'a, InvocationOutcome<Self::Output>> {
        Box::pin(async move {
            check_context(context)?;
            let conversation_id = ConversationId::from_str(&input.conversation)
                .map_err(|error| store_error(&error))?;
            let limit = page_limit(input.limit)?;
            if input.after.is_some() && input.snapshot.is_none() {
                return Err(RuntimeError::InvalidIdentifier);
            }
            let after = input.after.map(Sequence::new);
            let pinned = input
                .snapshot
                .as_ref()
                .map(|wire| snapshot_from_wire(conversation_id, wire))
                .transpose()?;
            let store = Arc::clone(&self.store);
            let waiter = wait(None);
            let (snapshot, page) = tokio::task::spawn_blocking(move || -> Result<_, StoreError> {
                let snapshot = match pinned {
                    Some(snapshot) => snapshot,
                    None => store
                        .head(conversation_id, &waiter)?
                        .ok_or(StoreError::NotFound {
                            conversation: conversation_id,
                        })?,
                };
                let page = store.read(
                    ReadRequest {
                        snapshot: snapshot.clone(),
                        after,
                        limit,
                    },
                    &waiter,
                )?;
                Ok((snapshot, page))
            })
            .await
            .map_err(|_| blocking_failure())?
            .map_err(|error| store_error(&error))?;
            read_page(conversation_id, &snapshot, &page)
        })
    }
}

fn read_page(
    conversation: ConversationId,
    snapshot: &ConversationSnapshot,
    page: &crate::MessagePage,
) -> Result<InvocationOutcome<ReadConversationOutput>, RuntimeError> {
    let mut response = ReadConversationOutput {
        conversation: conversation.to_string(),
        snapshot: snapshot_to_wire(snapshot),
        entries: Vec::new(),
        next: None,
    };
    let mut cut = false;
    for entry in &page.entries {
        response.entries.push(entry_to_wire(entry));
        if !fits_response(&response) {
            response.entries.pop();
            if response.entries.is_empty() {
                return Err(store_error(&StoreError::LimitExceeded(
                    ResourceLimit::PageBytes,
                )));
            }
            cut = true;
            break;
        }
    }
    response.next = if cut {
        response.entries.last().map(|entry| entry.sequence)
    } else {
        page.next.map(Sequence::get)
    };
    Ok(InvocationOutcome::Returned(response))
}

/// Measures the complete serialized response envelope, not only selected
/// fields, stopping at the declared bound while encoding.
fn fits_response(response: &ReadConversationOutput) -> bool {
    struct Limited(usize);
    impl io::Write for Limited {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() > self.0 {
                return Err(io::Error::new(io::ErrorKind::WriteZero, "read page bound"));
            }
            self.0 = self
                .0
                .checked_sub(bytes.len())
                .ok_or_else(|| io::Error::new(io::ErrorKind::WriteZero, "read page bound"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(&mut Limited(MAX_READ_BYTES), response).is_ok()
}

#[cfg(test)]
#[path = "../../tests/private/read.rs"]
mod tests;
