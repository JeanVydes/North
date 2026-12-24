//! `north.conversations.read`: snapshot-consistent pages of complete
//! native Norte messages. No content is truncated or reduced. The page budget
//! is enforced in one pass over the entries against the complete serialized
//! RAEP response frame; if an entry does not fit, the page stops before it
//! and returns its last included sequence as `next`.

use super::convert::{entry_to_wire, snapshot_from_wire, snapshot_to_wire};
use super::{Store, blocking_failure, check_context, page_limit, store_error, wait};
use crate::{
    ConversationId, ConversationSnapshot, ReadRequest, ResourceLimit, Sequence, StoreError,
};
use north_conversations_contract::{
    ConversationSnapshotWire, MAX_READ_BYTES, READ_NAME, READ_VERSION, ReadConversationInput,
    ReadConversationOutput, read_input_schema, read_output_schema,
};
use north_operation_api::{
    Idempotency, InvocationContext, InvocationOutcome, NorthDomain, OperationContractId,
    OperationDescriptor, OperationHandler, OperationSpec, ResourceRef, RuntimeFuture,
    RuntimeError, SideEffect,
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
            description: "Reads one bounded page of committed entries as complete native \
                 Norte messages. The response carries the exact snapshot descriptor; pass it \
                 back unchanged to read later pages. Evidence disposition is explicit: \
                 continuity proofs are never exposed."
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
            let (snapshot, page) =
                tokio::task::spawn_blocking(move || -> Result<_, StoreError> {
                    let snapshot = match pinned {
                        Some(snapshot) => snapshot,
                        None => store.head(conversation_id, &waiter)?.ok_or(
                            StoreError::NotFound {
                                conversation: conversation_id,
                            },
                        )?,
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

/// Counts serialized bytes without allocating their representation.
fn serialized_len<T: serde::Serialize>(value: &T) -> Result<usize, RuntimeError> {
    struct Counter(usize);
    impl io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 = self
                .0
                .checked_add(bytes.len())
                .ok_or_else(|| io::Error::new(io::ErrorKind::WriteZero, "size overflow"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter(0);
    serde_json::to_writer(&mut counter, value).map_err(|_| RuntimeError::InvalidIdentifier)?;
    Ok(counter.0)
}

/// Fixed overhead of the complete RAEP response frame around the domain output:
/// wire version, envelope header, UUID frame identifiers, correlation, response
/// kind and invocation outcome. Uses the widest `i64` timestamp so the
/// result is conservative for every real clock reading.
fn envelope_overhead() -> Result<usize, RuntimeError> {
    let null = serde_json::from_str("null").map_err(|_| RuntimeError::InvalidIdentifier)?;
    let response = north_domain::Response::Invoked(
        north_domain::InvocationOutcome::Returned(null),
    );
    let frame: north_domain::Frame = north_domain::Envelope::new(
        north_domain::FrameId::generate(),
        i64::MAX,
        north_domain::Correlation {
            request: north_domain::FrameId::generate(),
        },
        response,
    )
    .into();
    serialized_len(&frame)?
        .checked_sub(4)
        .ok_or(RuntimeError::InvalidIdentifier)
}

fn next_overhead(
    conversation: &str,
    snapshot: &ConversationSnapshotWire,
    next: Option<u64>,
    base: usize,
) -> Result<usize, RuntimeError> {
    let Some(next) = next else {
        return Ok(0);
    };
    let response = ReadConversationOutput {
        conversation: conversation.to_owned(),
        snapshot: snapshot.clone(),
        entries: Vec::new(),
        next: Some(next),
    };
    serialized_len(&response)?
        .checked_sub(base)
        .ok_or(RuntimeError::InvalidIdentifier)
}

fn read_page(
    conversation: ConversationId,
    snapshot: &ConversationSnapshot,
    page: &crate::MessagePage,
) -> Result<InvocationOutcome<ReadConversationOutput>, RuntimeError> {
    let conversation_text = conversation.to_string();
    let snapshot_wire = snapshot_to_wire(snapshot);
    let envelope = envelope_overhead()?;
    let base = serialized_len(&ReadConversationOutput {
        conversation: conversation_text.clone(),
        snapshot: snapshot_wire.clone(),
        entries: Vec::new(),
        next: None,
    })?;
    let mut entries = Vec::new();
    let mut entries_bytes = 0usize;
    let mut cut = false;
    for (index, entry) in page.entries.iter().enumerate() {
        let wire = entry_to_wire(entry);
        let wire_len = serialized_len(&wire)?;
        let increment = if entries.is_empty() {
            wire_len
        } else {
            1usize
                .checked_add(wire_len)
                .ok_or(RuntimeError::InvalidIdentifier)?
        };
        let candidate_next = if index.saturating_add(1) < page.entries.len() {
            Some(entry.sequence.get())
        } else {
            page.next.map(Sequence::get)
        };
        let next_extra = next_overhead(&conversation_text, &snapshot_wire, candidate_next, base)?;
        let together = base
            .checked_add(entries_bytes)
            .and_then(|value| value.checked_add(increment))
            .and_then(|value| value.checked_add(next_extra))
            .and_then(|value| value.checked_add(envelope));
        if together.is_none_or(|total| total > MAX_READ_BYTES) {
            if entries.is_empty() {
                return Err(store_error(&StoreError::LimitExceeded(
                    ResourceLimit::PageBytes,
                )));
            }
            cut = true;
            break;
        }
        entries.push(wire);
        entries_bytes = entries_bytes
            .checked_add(increment)
            .ok_or(RuntimeError::InvalidIdentifier)?;
    }
    let next = if cut {
        entries.last().map(|entry| entry.sequence)
    } else {
        page.next.map(Sequence::get)
    };
    let response = ReadConversationOutput {
        conversation: conversation_text,
        snapshot: snapshot_wire,
        entries,
        next,
    };
    if response.entries.is_empty() && response.next.is_some() {
        let total = serialized_len(&response)?
            .checked_add(envelope)
            .ok_or(RuntimeError::InvalidIdentifier)?;
        if total > MAX_READ_BYTES {
            return Err(store_error(&StoreError::LimitExceeded(
                ResourceLimit::PageBytes,
            )));
        }
    }
    Ok(InvocationOutcome::Returned(response))
}

#[cfg(test)]
#[path = "../../tests/private/read.rs"]
mod tests;
