//! `ConversationStore` implementation for the in-memory fixture.

use super::{FakeStore, FakeWriter, not_found};
use crate::common::faults::{backend_failure, consume};
use jiff::Timestamp;
use north_conversations::{
    AppendMessages, CommitReceipt, ConversationId, ConversationInfo, ConversationListing,
    ConversationPage, ConversationQuery, ConversationSnapshot, ConversationStore,
    CreateConversation, ForkConversation, ItemId, MessageEntry, MessagePage, MessageRef,
    ReadRequest, RenameConversation, RevertConversation, SegmentId, StorageOperation, StoreError,
    TransitionConversation, Wait,
};
use std::sync::atomic::Ordering;

impl ConversationStore for FakeStore {
    type Writer = FakeWriter;

    fn create(
        &self,
        request: CreateConversation,
        wait: &Wait,
    ) -> Result<CommitReceipt, StoreError> {
        self.create_impl(&request, wait)
    }

    fn read(&self, request: ReadRequest, wait: &Wait) -> Result<MessagePage, StoreError> {
        self.read_impl(&request, wait)
    }

    fn fork(
        &self,
        request: ForkConversation,
        wait: &Wait,
    ) -> Result<Option<CommitReceipt>, StoreError> {
        self.fork_impl(&request, wait)
    }

    fn revert(
        &self,
        writer: &mut Self::Writer,
        request: RevertConversation,
        wait: &Wait,
    ) -> Result<Option<CommitReceipt>, StoreError> {
        self.revert_impl(writer, &request, wait)
    }

    fn list(&self, query: ConversationQuery, _wait: &Wait) -> Result<ConversationPage, StoreError> {
        let conversations = self.lock();
        let mut entries = Vec::new();
        let mut next = None;
        for (id, conversation) in conversations.iter() {
            if query.after.is_some_and(|after| *id <= after) {
                continue;
            }
            if entries.len() >= query.limit.get() {
                next = Some(*id);
                break;
            }
            entries.push(ConversationListing::Available(Self::info(
                *id,
                conversation,
            )));
        }
        Ok(ConversationPage { entries, next })
    }

    fn get(
        &self,
        id: ConversationId,
        _wait: &Wait,
    ) -> Result<Option<ConversationInfo>, StoreError> {
        if consume(&self.faults.get_failures) {
            return Err(backend_failure(StorageOperation::Read));
        }
        if consume(&self.faults.get_missing) {
            return Ok(None);
        }
        Ok(self
            .lock()
            .get(&id)
            .map(|conversation| Self::info(id, conversation)))
    }

    fn head(
        &self,
        id: ConversationId,
        _wait: &Wait,
    ) -> Result<Option<ConversationSnapshot>, StoreError> {
        Ok(self
            .lock()
            .get(&id)
            .map(|conversation| Self::snapshot(id, conversation)))
    }

    fn snapshot(
        &self,
        id: ConversationId,
        segment: SegmentId,
        _wait: &Wait,
    ) -> Result<Option<ConversationSnapshot>, StoreError> {
        if segment != SegmentId::root(id) {
            return Ok(None);
        }
        self.head(id, &Wait::new(std::time::Duration::from_secs(1)))
    }

    fn segment_info(
        &self,
        id: ConversationId,
        segment: SegmentId,
        _wait: &Wait,
    ) -> Result<Option<ConversationInfo>, StoreError> {
        if segment != SegmentId::root(id) {
            return Ok(None);
        }
        self.get(id, &Wait::new(std::time::Duration::from_secs(1)))
    }

    fn resolve(
        &self,
        reference: MessageRef,
        _wait: &Wait,
    ) -> Result<Option<MessageEntry>, StoreError> {
        let conversations = self.lock();
        let Some(conversation) = conversations.get(&reference.conversation_id) else {
            return Ok(None);
        };
        Ok(conversation
            .messages
            .iter()
            .position(|stored| stored.id == reference.item_id)
            .and_then(|index| {
                conversation
                    .messages
                    .get(index)
                    .map(|stored| Self::entry(reference.conversation_id, index, stored))
            }))
    }

    fn max_segment_records(&self) -> Option<u64> {
        self.max_segment_records
    }

    fn find_item(
        &self,
        _conversation: ConversationId,
        _item_id: ItemId,
        _wait: &Wait,
    ) -> Result<Option<MessageEntry>, StoreError> {
        self.find_calls.fetch_add(1, Ordering::SeqCst);
        Ok(None)
    }

    fn acquire_writer(
        &self,
        id: ConversationId,
        _wait: &Wait,
    ) -> Result<Option<Self::Writer>, StoreError> {
        Ok(self
            .lock()
            .contains_key(&id)
            .then_some(FakeWriter { conversation: id }))
    }

    fn release_writer(&self, _writer: Self::Writer) -> Result<(), StoreError> {
        self.faults.release_calls.fetch_add(1, Ordering::SeqCst);
        if consume(&self.faults.release_failures) {
            return Err(backend_failure(StorageOperation::Lock));
        }
        Ok(())
    }

    fn append(
        &self,
        writer: &mut Self::Writer,
        request: AppendMessages,
        _wait: &Wait,
    ) -> Result<CommitReceipt, StoreError> {
        let mut conversations = self.lock();
        let conversation = conversations
            .get_mut(&writer.conversation)
            .ok_or(not_found(writer.conversation))?;
        if conversation.content_revision != request.expected {
            return Err(StoreError::RevisionConflict {
                expected: request.expected,
                actual: conversation.content_revision,
            });
        }
        conversation.messages.extend(Self::stored(request.messages));
        conversation.revision = conversation.revision.incremented()?;
        conversation.content_revision = conversation.content_revision.incremented()?;
        conversation.updated_at = Timestamp::now();
        Ok(Self::receipt(
            request.operation_id,
            writer.conversation,
            conversation,
        ))
    }

    fn rename(
        &self,
        id: ConversationId,
        request: RenameConversation,
        _wait: &Wait,
    ) -> Result<CommitReceipt, StoreError> {
        let mut conversations = self.lock();
        let conversation = conversations.get_mut(&id).ok_or(not_found(id))?;
        conversation.name = request.name;
        conversation.revision = conversation.revision.incremented()?;
        conversation.updated_at = Timestamp::now();
        Ok(Self::receipt(request.operation_id, id, conversation))
    }

    fn transition(
        &self,
        writer: &mut Self::Writer,
        request: TransitionConversation,
        _wait: &Wait,
    ) -> Result<CommitReceipt, StoreError> {
        let mut conversations = self.lock();
        let conversation = conversations
            .get_mut(&writer.conversation)
            .ok_or(not_found(writer.conversation))?;
        if conversation.content_revision != request.expected {
            return Err(StoreError::RevisionConflict {
                expected: request.expected,
                actual: conversation.content_revision,
            });
        }
        conversation.messages = Self::stored(request.messages);
        conversation.revision = conversation.revision.incremented()?;
        conversation.content_revision = conversation.content_revision.incremented()?;
        conversation.updated_at = Timestamp::now();
        Ok(Self::receipt(
            request.operation_id,
            writer.conversation,
            conversation,
        ))
    }

    fn delete(&self, writer: Self::Writer, _wait: &Wait) -> Result<(), StoreError> {
        self.lock().remove(&writer.conversation);
        self.retired
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(writer.conversation);
        Ok(())
    }
}
