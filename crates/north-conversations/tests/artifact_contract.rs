//! Contract tests for backend-agnostic conversation-scoped artifacts and `StoreAdapter`.

use jiff::Timestamp;
use norte_core::{BlobId, MediaKind, MimeType};
use north_conversations::service::adapter::StoreAdapter;
use north_conversations::{
    AppendMessages, ArtifactLimits, ArtifactName, ArtifactRecord, CommitReceipt,
    ConversationArtifactMeta, ConversationId, ConversationInfo, ConversationPage,
    ConversationQuery, ConversationSnapshot, ConversationStore, CreateConversation,
    ForkConversation, InvalidInput, MAX_ARTIFACT_NAME_BYTES, MessageEntry, MessagePage, MessageRef,
    PutArtifact, ReadRequest, RenameConversation, RevertConversation, SegmentId, StoreError,
    TransitionConversation, Wait,
};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Default)]
struct MemoryArtifacts {
    items: Mutex<BTreeMap<(ConversationId, BlobId), ArtifactRecord>>,
}

impl ConversationStore for MemoryArtifacts {
    type Writer = ();

    fn create(&self, _: CreateConversation, _: &Wait) -> Result<CommitReceipt, StoreError> {
        Err(StoreError::Unsupported)
    }
    fn list(&self, _: ConversationQuery, _: &Wait) -> Result<ConversationPage, StoreError> {
        Err(StoreError::Unsupported)
    }
    fn get(&self, _: ConversationId, _: &Wait) -> Result<Option<ConversationInfo>, StoreError> {
        Err(StoreError::Unsupported)
    }
    fn head(
        &self,
        _: ConversationId,
        _: &Wait,
    ) -> Result<Option<ConversationSnapshot>, StoreError> {
        Err(StoreError::Unsupported)
    }
    fn snapshot(
        &self,
        _: ConversationId,
        _: SegmentId,
        _: &Wait,
    ) -> Result<Option<ConversationSnapshot>, StoreError> {
        Err(StoreError::Unsupported)
    }
    fn segment_info(
        &self,
        _: ConversationId,
        _: SegmentId,
        _: &Wait,
    ) -> Result<Option<ConversationInfo>, StoreError> {
        Err(StoreError::Unsupported)
    }
    fn read(&self, _: ReadRequest, _: &Wait) -> Result<MessagePage, StoreError> {
        Err(StoreError::Unsupported)
    }
    fn resolve(&self, _: MessageRef, _: &Wait) -> Result<Option<MessageEntry>, StoreError> {
        Err(StoreError::Unsupported)
    }
    fn acquire_writer(
        &self,
        _: ConversationId,
        _: &Wait,
    ) -> Result<Option<Self::Writer>, StoreError> {
        Err(StoreError::Unsupported)
    }
    fn release_writer(&self, (): Self::Writer) -> Result<(), StoreError> {
        Err(StoreError::Unsupported)
    }
    fn append(
        &self,
        (): &mut (),
        _: AppendMessages,
        _: &Wait,
    ) -> Result<CommitReceipt, StoreError> {
        Err(StoreError::Unsupported)
    }
    fn rename(
        &self,
        _: ConversationId,
        _: RenameConversation,
        _: &Wait,
    ) -> Result<CommitReceipt, StoreError> {
        Err(StoreError::Unsupported)
    }
    fn transition(
        &self,
        (): &mut (),
        _: TransitionConversation,
        _: &Wait,
    ) -> Result<CommitReceipt, StoreError> {
        Err(StoreError::Unsupported)
    }
    fn fork(&self, _: ForkConversation, _: &Wait) -> Result<Option<CommitReceipt>, StoreError> {
        Err(StoreError::Unsupported)
    }
    fn revert(
        &self,
        (): &mut (),
        _: RevertConversation,
        _: &Wait,
    ) -> Result<Option<CommitReceipt>, StoreError> {
        Err(StoreError::Unsupported)
    }
    fn delete(&self, (): (), _: &Wait) -> Result<(), StoreError> {
        Err(StoreError::Unsupported)
    }
    fn put_artifact(
        &self,
        req: PutArtifact,
        _: &Wait,
    ) -> Result<ConversationArtifactMeta, StoreError> {
        if req.bytes.is_empty() {
            return Err(StoreError::InvalidInput(InvalidInput::EmptyArtifact));
        }
        let id = BlobId::of(&req.bytes);
        let meta = ConversationArtifactMeta {
            id,
            conversation: req.conversation,
            kind: req.kind,
            mime: req.mime,
            bytes: u64::try_from(req.bytes.len()).map_err(|_| StoreError::Overflow)?,
            name: req.name,
            stored_at: Timestamp::now(),
        };
        self.items
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry((req.conversation, id))
            .or_insert_with(|| ArtifactRecord {
                meta: meta.clone(),
                bytes: req.bytes,
            });
        Ok(meta)
    }
    fn get_artifact(
        &self,
        conversation: ConversationId,
        id: BlobId,
        _: &Wait,
    ) -> Result<Option<ArtifactRecord>, StoreError> {
        Ok(self
            .items
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(conversation, id))
            .cloned())
    }
    fn artifact_meta(
        &self,
        conversation: ConversationId,
        id: BlobId,
        _: &Wait,
    ) -> Result<Option<ConversationArtifactMeta>, StoreError> {
        Ok(self
            .items
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(conversation, id))
            .map(|r| r.meta.clone()))
    }
    fn list_artifacts(
        &self,
        conversation: ConversationId,
        _: &Wait,
    ) -> Result<Vec<ConversationArtifactMeta>, StoreError> {
        Ok(self
            .items
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|((c, _), _)| *c == conversation)
            .map(|(_, r)| r.meta.clone())
            .collect())
    }
    fn delete_artifact(
        &self,
        conversation: ConversationId,
        id: BlobId,
        _: &Wait,
    ) -> Result<bool, StoreError> {
        Ok(self
            .items
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&(conversation, id))
            .is_some())
    }
}

#[test]
fn artifact_name_rejects_traversal_and_control_chars() {
    for bad in [
        "",
        "   ",
        ".",
        "..",
        "a/b.png",
        "a\\b.png",
        "a..b.png",
        "bad\0.png",
        "bad\n.png",
    ] {
        assert!(matches!(
            ArtifactName::new(bad),
            Err(StoreError::InvalidInput(InvalidInput::InvalidArtifactName))
        ));
    }
    let long = "a".repeat(MAX_ARTIFACT_NAME_BYTES + 1);
    assert!(ArtifactName::new(long).is_err());
    assert!(serde_json::from_str::<ArtifactName>("\"../escape.pdf\"").is_err());
    let ok = ArtifactName::new("report-v1.pdf").expect("valid");
    assert_eq!(ok.as_str(), "report-v1.pdf");
    let limits = ArtifactLimits::default();
    assert_eq!(limits.max_artifact_bytes, 16 * 1024 * 1024);
}

#[test]
fn store_adapter_delegates_and_isolates_conversations() {
    let adapter = StoreAdapter::new(MemoryArtifacts::default());
    let wait = Wait::new(Duration::from_secs(5));
    let conv_a = ConversationId::generate();
    let conv_b = ConversationId::generate();
    let bytes = b"%PDF-1.7\nhello\n".to_vec();
    let mime = MimeType::new("application/pdf").expect("mime");
    let meta = adapter
        .put_artifact(
            PutArtifact {
                conversation: conv_a,
                kind: MediaKind::Document,
                mime,
                name: Some(ArtifactName::new("doc.pdf").expect("name")),
                bytes: bytes.clone(),
            },
            &wait,
        )
        .expect("put");
    assert_eq!(meta.id, BlobId::of(&bytes));
    assert_eq!(meta.conversation, conv_a);
    let back = adapter
        .get_artifact(conv_a, meta.id, &wait)
        .expect("get")
        .expect("present");
    assert_eq!(back.bytes, bytes);
    assert!(
        adapter
            .get_artifact(conv_b, meta.id, &wait)
            .expect("isolated")
            .is_none()
    );
    assert!(
        adapter
            .artifact_meta(conv_b, meta.id, &wait)
            .expect("isolated meta")
            .is_none()
    );
    assert_eq!(
        adapter.list_artifacts(conv_a, &wait).expect("list a").len(),
        1
    );
    assert_eq!(
        adapter.list_artifacts(conv_b, &wait).expect("list b"),
        [] as [ConversationArtifactMeta; 0]
    );
    assert!(
        !adapter
            .delete_artifact(conv_b, meta.id, &wait)
            .expect("del b")
    );
    assert!(
        adapter
            .delete_artifact(conv_a, meta.id, &wait)
            .expect("del a")
    );
    assert!(
        adapter
            .get_artifact(conv_a, meta.id, &wait)
            .expect("gone")
            .is_none()
    );
}
