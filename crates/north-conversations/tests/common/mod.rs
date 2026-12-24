#![allow(
    dead_code,
    reason = "shared test fixture used by several test binaries"
)]
//! Minimal in-memory `ConversationStore` backend used only by North-side
//! contract tests. It implements the standard trait with ordinary
//! semantics so handler and adapter tests exercise the real contract
//! without any storage backend; production backends live outside North.

use jiff::Timestamp;
use norte_core::{Digest, Message};
use north_conversations::{
    AppendMessages, BackendFailure, CommitReceipt, ContentRevision, ConversationId,
    ConversationInfo, ConversationListing, ConversationMetadata, ConversationPage,
    ConversationQuery, ConversationSnapshot, ConversationStore, ConversationVersion,
    CreateConversation, ForkConversation, ItemId, MessageBoundary, MessageEntry, MessagePage,
    MessageProvenance, MessageRef, NewMessage, OperationId, ReadRequest, RenameConversation,
    RevertConversation, Revision, SCHEMA_VERSION, SegmentId, SegmentOrigin, Sequence,
    StorageOperation, StoreError, TransitionConversation, Wait,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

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

#[derive(Default)]
pub(crate) struct FaultControl {
    release_calls: AtomicUsize,
    release_failures: AtomicUsize,
    get_failures: AtomicUsize,
    get_missing: AtomicUsize,
}

impl FaultControl {
    pub(crate) fn fail_release(&self, count: usize) {
        self.release_failures.store(count, Ordering::SeqCst);
    }

    pub(crate) fn fail_get(&self, count: usize) {
        self.get_failures.store(count, Ordering::SeqCst);
    }

    pub(crate) fn hide_get(&self, count: usize) {
        self.get_missing.store(count, Ordering::SeqCst);
    }

    pub(crate) fn release_calls(&self) -> usize {
        self.release_calls.load(Ordering::SeqCst)
    }
}

fn consume(counter: &AtomicUsize) -> bool {
    let mut current = counter.load(Ordering::SeqCst);
    loop {
        let Some(next) = current.checked_sub(1) else {
            return false;
        };
        match counter.compare_exchange(current, next, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return true,
            Err(actual) => current = actual,
        }
    }
}

fn backend_failure(operation: StorageOperation) -> StoreError {
    StoreError::Backend(BackendFailure {
        operation,
        source: Box::new(std::io::Error::other("injected backend failure")),
    })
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

impl ConversationStore for FakeStore {
    type Writer = FakeWriter;

    fn create(
        &self,
        request: CreateConversation,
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
            messages: Self::stored(request.messages),
        };
        let receipt = Self::receipt(request.operation_id, request.id, &conversation);
        conversations.insert(request.id, conversation);
        Ok(receipt)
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

    fn read(&self, request: ReadRequest, _wait: &Wait) -> Result<MessagePage, StoreError> {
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

    fn fork(
        &self,
        request: ForkConversation,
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

    fn revert(
        &self,
        writer: &mut Self::Writer,
        request: RevertConversation,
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

    fn delete(&self, writer: Self::Writer, _wait: &Wait) -> Result<(), StoreError> {
        self.lock().remove(&writer.conversation);
        self.retired
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(writer.conversation);
        Ok(())
    }
}

/// Builds one assistant message containing every Norte part family, with
/// continuity tokens embedded in every holder that supports them.
pub(crate) fn rich_message() -> Result<norte_core::Message, Box<dyn std::error::Error>> {
    use norte_core::{
        Citation, CitationSource, ContinuityScope, ContinuityToken, ExtensionPart, MediaKind,
        MediaPart, MediaSource, Message, MimeType, Part, ProviderTool, ProviderToolCallPart,
        ProviderToolResultPart, ReasoningPart, ReasoningVisibility, RefusalPart, Role, TextPart,
        ToolCallPart, ToolResultPart, WireFamily,
    };
    let token = ContinuityToken::new(
        WireFamily::new("test.wire")?,
        ContinuityScope::Any,
        1,
        vec![1, 2, 3],
    );
    let call = norte_core::CallId::new();
    let media = Part::Media(MediaPart::new(
        MediaKind::Image,
        MediaSource::Url("https://example.test/image.png".into()),
        MimeType::new("image/png")?,
    ));
    let tool_call = Part::ToolCall(ToolCallPart {
        call_id: call,
        name: norte_core::ToolName::new("calc")?,
        arguments: serde_json::from_str("{\"n\":2}")?,
        continuity: Some(token.clone()),
    });
    let tool_result = Part::ToolResult(ToolResultPart {
        call_id: call,
        parts: vec![media.clone()],
        structured: Some(serde_json::from_str("{\"ok\":true}")?),
        is_error: false,
    });
    let provider = ProviderTool {
        namespace: "acme".into(),
        name: "search".into(),
    };
    let provider_call = Part::ProviderToolCall(ProviderToolCallPart {
        call_id: call,
        tool: provider.clone(),
        input: serde_json::from_str("{}")?,
        continuity: Some(token.clone()),
    });
    let provider_result = Part::ProviderToolResult(ProviderToolResultPart {
        call_id: call,
        tool: provider,
        output: serde_json::from_str("{}")?,
        citations: vec![],
        continuity: Some(token.clone()),
    });
    let text = Part::Text(TextPart {
        text: "rich".into(),
        citations: vec![Citation {
            source: CitationSource::Url("https://example.test/source".into()),
            title: Some("source".into()),
        }],
        continuity: Some(token.clone()),
    });
    let reasoning = Part::Reasoning(ReasoningPart {
        visibility: ReasoningVisibility::Full,
        text: "why".into(),
        continuity: Some(token.clone()),
    });
    let refusal = Part::Refusal(RefusalPart {
        text: "cannot".into(),
    });
    let extension = Part::Extension(ExtensionPart {
        namespace: "acme.custom".into(),
        data: serde_json::from_str("{\"k\":1}")?,
    });
    Ok(Message::new(
        Role::Assistant,
        vec![
            text,
            reasoning,
            media,
            tool_call,
            tool_result,
            provider_call,
            provider_result,
            refusal,
            extension,
        ],
    ))
}
