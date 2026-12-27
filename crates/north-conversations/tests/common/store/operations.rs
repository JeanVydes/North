//! Bulk operations for the in-memory conversation fixture.

use super::{FakeConversation, FakeStore, FakeWriter, Stored, not_found};
use jiff::Timestamp;
use north_conversations::{
    CommitReceipt, ContentRevision, ConversationId, CreateConversation, ForkConversation, ItemId,
    MessageEntry, MessagePage, MessageProvenance, MessageRef, NewMessage, OperationId, ReadRequest,
    RevertConversation, Revision, SegmentId, Sequence, StoreError, Wait,
};

impl FakeStore {
    pub(super) fn create_impl(
        &self,
        request: &CreateConversation,
        _wait: &Wait,
    ) -> Result<CommitReceipt, StoreError> {
        if self
            .retired
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&request.id)
        {
            return Err(StoreError::RetiredConversation {
                conversation: request.id,
            });
        }
        let mut conversations = self.lock();
        if let Some(existing) = conversations.get(&request.id) {
            if existing.create_operation == request.operation_id {
                return Ok(Self::receipt(request.operation_id, request.id, existing));
            }
            return Err(StoreError::AlreadyExists {
                conversation: request.id,
            });
        }
        let now = Timestamp::now();
        let has_messages = !request.messages.is_empty();
        let conversation = FakeConversation {
            name: request.name.clone(),
            created_at: now,
            updated_at: now,
            revision: Revision::ZERO.incremented()?,
            content_revision: if has_messages {
                ContentRevision::ZERO.incremented()?
            } else {
                ContentRevision::ZERO
            },
            create_operation: request.operation_id,
            messages: Self::stored(request.messages.clone()),
        };
        let receipt = Self::receipt(request.operation_id, request.id, &conversation);
        conversations.insert(request.id, conversation);
        Ok(receipt)
    }

    pub(super) fn read_impl(
        &self,
        request: &ReadRequest,
        _wait: &Wait,
    ) -> Result<MessagePage, StoreError> {
        let id = request.snapshot.conversation_id;
        let conversations = self.lock();
        let conversation = conversations.get(&id).ok_or(not_found(id))?;
        if request.snapshot.segment_id != SegmentId::root(id) {
            return Err(StoreError::SnapshotUnavailable);
        }
        let after = request.after.map_or(0, Sequence::get);
        let through = request.snapshot.through.get();
        let mut entries = Vec::new();
        let mut next = None;
        for (index, stored) in conversation.messages.iter().enumerate() {
            let sequence = index as u64;
            if sequence > through {
                continue;
            }
            if sequence <= after && request.after.is_some() {
                continue;
            }
            if entries.len() >= request.limit.get() {
                next = Some(Sequence::new(sequence.saturating_sub(1)));
                break;
            }
            entries.push(Self::entry(id, index, stored));
        }
        Ok(MessagePage { entries, next })
    }

    pub(super) fn fork_impl(
        &self,
        request: &ForkConversation,
        _wait: &Wait,
    ) -> Result<Option<CommitReceipt>, StoreError> {
        let mut conversations = self.lock();
        let Some(source) = conversations.get(&request.source.conversation_id) else {
            return Ok(None);
        };
        let keep = Self::prefix_index(source, request.source, request.boundary)?;
        let now = Timestamp::now();
        let messages = source
            .messages
            .iter()
            .take(keep)
            .map(|stored| Stored {
                id: ItemId::generate(),
                message: stored.message.clone(),
                provenance: stored.provenance.clone(),
                evidence: stored.evidence.clone(),
            })
            .collect();
        let conversation = FakeConversation {
            name: request.name.clone(),
            created_at: now,
            updated_at: now,
            revision: Revision::ZERO.incremented()?,
            content_revision: ContentRevision::ZERO.incremented()?,
            create_operation: request.operation_id,
            messages,
        };
        let receipt = Self::receipt(request.operation_id, request.destination, &conversation);
        conversations.insert(request.destination, conversation);
        Ok(Some(receipt))
    }

    pub(super) fn revert_impl(
        &self,
        writer: &mut FakeWriter,
        request: &RevertConversation,
        _wait: &Wait,
    ) -> Result<Option<CommitReceipt>, StoreError> {
        let mut conversations = self.lock();
        let conversation = conversations
            .get_mut(&writer.conversation)
            .ok_or(not_found(writer.conversation))?;
        // Boundaries are resolved against the writer's own conversation by
        // item identity; the reference's conversation must match it.
        if request.source.conversation_id != writer.conversation {
            return Err(StoreError::InvalidInput(
                north_conversations::InvalidInput::InvalidSource,
            ));
        }
        if conversation.content_revision != request.expected {
            return Err(StoreError::RevisionConflict {
                expected: request.expected,
                actual: conversation.content_revision,
            });
        }
        let keep = Self::prefix_index(conversation, request.source, request.boundary)?;
        conversation.messages.truncate(keep);
        conversation.revision = conversation.revision.incremented()?;
        conversation.content_revision = conversation.content_revision.incremented()?;
        conversation.updated_at = Timestamp::now();
        Ok(Some(Self::receipt(
            request.operation_id,
            writer.conversation,
            conversation,
        )))
    }
}
