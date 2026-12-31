//! Backend-independent adaptation of a concrete store to the service handle.

use crate::artifact::{ArtifactRecord, ConversationArtifactMeta, PutArtifact};
use crate::commit::CommitReceipt;
use crate::error::StoreError;
use crate::history::{
    ConversationInfo, ConversationPage, ConversationQuery, ConversationSnapshot, MessageEntry,
    MessagePage, MessageRef, ReadRequest,
};
use crate::identity::{ConversationId, SegmentId};
use crate::mutation::{
    AppendMessages, CreateConversation, ForkConversation, RenameConversation, RevertConversation,
    TransitionConversation,
};
use crate::service::writer::{ConversationWriter, ReleaseWriter, StoreIdentity};
use crate::store::ConversationStore;
use crate::writer::Wait;
use norte_core::BlobId;
use std::any::Any;
use std::sync::Arc;

struct BackendRelease<S> {
    store: Arc<S>,
}

impl<S> ReleaseWriter for BackendRelease<S>
where
    S: ConversationStore + 'static,
    S::Writer: 'static,
{
    fn release(&self, writer: Box<dyn Any + Send>) -> Result<(), StoreError> {
        let backend = writer
            .downcast::<S::Writer>()
            .map_err(|_| StoreError::InvalidWriter)?;
        self.store.release_writer(*backend)
    }
}

/// Adapts any `'static` backend to the fixed, backend-independent writer.
pub struct StoreAdapter<S> {
    store: Arc<S>,
    identity: Arc<StoreIdentity>,
    release: Arc<dyn ReleaseWriter>,
}

impl<S> StoreAdapter<S>
where
    S: ConversationStore + 'static,
    S::Writer: 'static,
{
    /// Wraps one initialized backend.
    pub fn new(store: S) -> Self {
        let store = Arc::new(store);
        let identity = Arc::new(StoreIdentity::new());
        let release: Arc<dyn ReleaseWriter> = Arc::new(BackendRelease {
            store: Arc::clone(&store),
        });
        Self {
            store,
            identity,
            release,
        }
    }

    fn backend_writer<'a>(
        &self,
        writer: &'a mut ConversationWriter,
    ) -> Result<&'a mut S::Writer, StoreError> {
        if !Arc::ptr_eq(&writer.owner, &self.identity) {
            return Err(StoreError::InvalidWriter);
        }
        writer
            .writer
            .as_mut()
            .and_then(|backend| backend.downcast_mut::<S::Writer>())
            .ok_or(StoreError::InvalidWriter)
    }

    fn take_writer(&self, mut writer: ConversationWriter) -> Result<S::Writer, StoreError> {
        if !Arc::ptr_eq(&writer.owner, &self.identity) {
            return Err(StoreError::InvalidWriter);
        }
        let backend = writer.writer.take().ok_or(StoreError::InvalidWriter)?;
        backend
            .downcast::<S::Writer>()
            .map(|backend| *backend)
            .map_err(|_| StoreError::InvalidWriter)
    }
}

impl<S> ConversationStore for StoreAdapter<S>
where
    S: ConversationStore + 'static,
    S::Writer: 'static,
{
    type Writer = ConversationWriter;

    fn create(
        &self,
        request: CreateConversation,
        wait: &Wait,
    ) -> Result<CommitReceipt, StoreError> {
        self.store.create(request, wait)
    }

    fn list(&self, query: ConversationQuery, wait: &Wait) -> Result<ConversationPage, StoreError> {
        self.store.list(query, wait)
    }

    fn get(&self, id: ConversationId, wait: &Wait) -> Result<Option<ConversationInfo>, StoreError> {
        self.store.get(id, wait)
    }

    fn head(
        &self,
        id: ConversationId,
        wait: &Wait,
    ) -> Result<Option<ConversationSnapshot>, StoreError> {
        self.store.head(id, wait)
    }

    fn snapshot(
        &self,
        id: ConversationId,
        segment: SegmentId,
        wait: &Wait,
    ) -> Result<Option<ConversationSnapshot>, StoreError> {
        self.store.snapshot(id, segment, wait)
    }

    fn segment_info(
        &self,
        id: ConversationId,
        segment: SegmentId,
        wait: &Wait,
    ) -> Result<Option<ConversationInfo>, StoreError> {
        self.store.segment_info(id, segment, wait)
    }

    fn read(&self, request: ReadRequest, wait: &Wait) -> Result<MessagePage, StoreError> {
        self.store.read(request, wait)
    }

    fn resolve(
        &self,
        reference: MessageRef,
        wait: &Wait,
    ) -> Result<Option<MessageEntry>, StoreError> {
        self.store.resolve(reference, wait)
    }

    fn find_item(
        &self,
        conversation: ConversationId,
        item_id: crate::identity::ItemId,
        wait: &Wait,
    ) -> Result<Option<MessageEntry>, StoreError> {
        self.store.find_item(conversation, item_id, wait)
    }

    fn max_segment_records(&self) -> Option<u64> {
        self.store.max_segment_records()
    }

    fn acquire_writer(
        &self,
        id: ConversationId,
        wait: &Wait,
    ) -> Result<Option<Self::Writer>, StoreError> {
        Ok(self.store.acquire_writer(id, wait)?.map(|writer| {
            ConversationWriter::new(
                Arc::clone(&self.identity),
                Box::new(writer),
                Arc::clone(&self.release),
            )
        }))
    }

    fn release_writer(&self, writer: Self::Writer) -> Result<(), StoreError> {
        if !Arc::ptr_eq(&writer.owner, &self.identity) {
            return Err(StoreError::InvalidWriter);
        }
        writer.release()
    }

    fn append(
        &self,
        writer: &mut Self::Writer,
        request: AppendMessages,
        wait: &Wait,
    ) -> Result<CommitReceipt, StoreError> {
        let backend = self.backend_writer(writer)?;
        self.store.append(backend, request, wait)
    }

    fn rename(
        &self,
        id: ConversationId,
        request: RenameConversation,
        wait: &Wait,
    ) -> Result<CommitReceipt, StoreError> {
        self.store.rename(id, request, wait)
    }

    fn transition(
        &self,
        writer: &mut Self::Writer,
        request: TransitionConversation,
        wait: &Wait,
    ) -> Result<CommitReceipt, StoreError> {
        let backend = self.backend_writer(writer)?;
        self.store.transition(backend, request, wait)
    }

    fn fork(
        &self,
        request: ForkConversation,
        wait: &Wait,
    ) -> Result<Option<CommitReceipt>, StoreError> {
        self.store.fork(request, wait)
    }

    fn revert(
        &self,
        writer: &mut Self::Writer,
        request: RevertConversation,
        wait: &Wait,
    ) -> Result<Option<CommitReceipt>, StoreError> {
        let backend = self.backend_writer(writer)?;
        self.store.revert(backend, request, wait)
    }

    fn delete(&self, writer: Self::Writer, wait: &Wait) -> Result<(), StoreError> {
        let backend = self.take_writer(writer)?;
        self.store.delete(backend, wait)
    }

    fn put_artifact(
        &self,
        request: PutArtifact,
        wait: &Wait,
    ) -> Result<ConversationArtifactMeta, StoreError> {
        self.store.put_artifact(request, wait)
    }

    fn get_artifact(
        &self,
        conversation: ConversationId,
        id: BlobId,
        wait: &Wait,
    ) -> Result<Option<ArtifactRecord>, StoreError> {
        self.store.get_artifact(conversation, id, wait)
    }

    fn artifact_meta(
        &self,
        conversation: ConversationId,
        id: BlobId,
        wait: &Wait,
    ) -> Result<Option<ConversationArtifactMeta>, StoreError> {
        self.store.artifact_meta(conversation, id, wait)
    }

    fn list_artifacts(
        &self,
        conversation: ConversationId,
        wait: &Wait,
    ) -> Result<Vec<ConversationArtifactMeta>, StoreError> {
        self.store.list_artifacts(conversation, wait)
    }

    fn delete_artifact(
        &self,
        conversation: ConversationId,
        id: BlobId,
        wait: &Wait,
    ) -> Result<bool, StoreError> {
        self.store.delete_artifact(conversation, id, wait)
    }
}
