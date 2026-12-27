//! In-memory `ConversationStore` fixture state and helpers.

use super::FaultControl;
use jiff::Timestamp;
use norte_core::{Digest, Message};
use north_conversations::{
    CommitReceipt, ContentRevision, ConversationId, ConversationInfo, ConversationMetadata,
    ConversationSnapshot, ConversationVersion, ItemId, MessageBoundary, MessageEntry,
    MessageProvenance, MessageRef, NewMessage, OperationId, Revision, SCHEMA_VERSION, SegmentId,
    SegmentOrigin, Sequence, StoreError,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, atomic::AtomicUsize},
};

mod operations;
mod service;

pub(crate) struct FakeWriter {
    conversation: ConversationId,
}

struct Stored {
    id: ItemId,
    message: Message,
    provenance: MessageProvenance,
    evidence: north_conversations::MessageEvidence,
}

struct FakeConversation {
    name: north_conversations::ConversationName,
    created_at: Timestamp,
    updated_at: Timestamp,
    revision: Revision,
    content_revision: ContentRevision,
    create_operation: OperationId,
    messages: Vec<Stored>,
}

pub(crate) struct FakeStore {
    conversations: Mutex<BTreeMap<ConversationId, FakeConversation>>,
    retired: Mutex<BTreeSet<ConversationId>>,
    max_segment_records: Option<u64>,
    find_calls: Arc<AtomicUsize>,
    faults: Arc<FaultControl>,
}

impl Default for FakeStore {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeStore {
    pub(crate) fn new() -> Self {
        Self {
            conversations: Mutex::new(BTreeMap::new()),
            retired: Mutex::new(BTreeSet::new()),
            max_segment_records: None,
            find_calls: Arc::new(AtomicUsize::new(0)),
            faults: Arc::new(FaultControl::default()),
        }
    }

    pub(crate) fn with_faults() -> (Self, Arc<FaultControl>) {
        let faults = Arc::new(FaultControl::default());
        (
            Self {
                conversations: Mutex::new(BTreeMap::new()),
                retired: Mutex::new(BTreeSet::new()),
                max_segment_records: None,
                find_calls: Arc::new(AtomicUsize::new(0)),
                faults: Arc::clone(&faults),
            },
            faults,
        )
    }

    pub(crate) fn probe(max_segment_records: Option<u64>) -> (Self, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        (
            Self {
                conversations: Mutex::new(BTreeMap::new()),
                retired: Mutex::new(BTreeSet::new()),
                max_segment_records,
                find_calls: Arc::clone(&calls),
                faults: Arc::new(FaultControl::default()),
            },
            calls,
        )
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<ConversationId, FakeConversation>> {
        self.conversations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn receipt(
        operation: OperationId,
        id: ConversationId,
        conversation: &FakeConversation,
    ) -> CommitReceipt {
        CommitReceipt {
            operation_id: operation,
            conversation_id: id,
            segment_id: SegmentId::root(id),
            revision: conversation.revision,
            content_revision: conversation.content_revision,
            committed_at: Timestamp::now(),
        }
    }

    fn info(id: ConversationId, conversation: &FakeConversation) -> ConversationInfo {
        ConversationInfo {
            metadata: ConversationMetadata {
                schema_version: SCHEMA_VERSION,
                conversation_id: id,
                segment_id: SegmentId::root(id),
                name: conversation.name.clone(),
                created_at: conversation.created_at,
                segment_created_at: conversation.created_at,
                previous: None,
                next: None,
                origin: SegmentOrigin::Original,
            },
            version: ConversationVersion {
                revision: conversation.revision,
                content_revision: conversation.content_revision,
            },
            updated_at: conversation.updated_at,
        }
    }

    fn snapshot(id: ConversationId, conversation: &FakeConversation) -> ConversationSnapshot {
        ConversationSnapshot {
            conversation_id: id,
            segment_id: SegmentId::root(id),
            version: ConversationVersion {
                revision: conversation.revision,
                content_revision: conversation.content_revision,
            },
            through: Sequence::new(
                u64::try_from(conversation.messages.len().saturating_sub(1)).unwrap_or(0),
            ),
            commit_digest: Digest::of(id.to_string().as_bytes()),
            record_count: conversation.messages.len() as u64,
            transition_seed_messages: 0,
        }
    }

    fn entry(id: ConversationId, index: usize, stored: &Stored) -> MessageEntry {
        MessageEntry {
            reference: MessageRef {
                conversation_id: id,
                segment_id: SegmentId::root(id),
                item_id: stored.id,
            },
            sequence: Sequence::new(index as u64),
            message: stored.message.clone(),
            provenance: stored.provenance.clone(),
            evidence: stored.evidence.clone(),
        }
    }

    fn stored(messages: Vec<NewMessage>) -> Vec<Stored> {
        messages
            .into_iter()
            .map(|message| Stored {
                id: message.id,
                message: message.message,
                provenance: message.provenance,
                evidence: message.evidence,
            })
            .collect()
    }

    fn prefix_index(
        conversation: &FakeConversation,
        source: MessageRef,
        boundary: MessageBoundary,
    ) -> Result<usize, StoreError> {
        let position = conversation
            .messages
            .iter()
            .position(|stored| stored.id == source.item_id)
            .ok_or(StoreError::InvalidInput(
                north_conversations::InvalidInput::InvalidBoundary,
            ))?;
        Ok(match boundary {
            MessageBoundary::Through => position.saturating_add(1),
            MessageBoundary::Before => position,
        })
    }
}

fn not_found(id: ConversationId) -> StoreError {
    StoreError::NotFound { conversation: id }
}
