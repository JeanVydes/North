//! Conversational history contract and standard remote operations.
//!
//! `ConversationStore` is the canonical API consumers use. This crate owns
//! identities, metadata, records, commits, reads, mutations, writer
//! waiting, typed errors and the backend-independent service adapter. It
//! contains no storage backend and no extension lifecycle: a backend
//! implementation (for example the `JSONL` extension in `NorthExtensions`)
//! implements [`ConversationStore`] with its own writer type and publishes
//! it through [`service::adapter::StoreAdapter`]. The remote operations
//! in [`operation`] are registered from that adapted store, so client
//! contracts stay independent of the backend that happens to serve them.

pub mod artifact;
pub mod commit;
pub mod contract;
pub mod error;
pub mod evidence;
pub mod history;
pub mod identity;
pub mod metadata;
pub mod mutation;
pub mod operation;
pub mod provenance;
pub mod service;
pub mod store;
pub mod writer;

pub use artifact::{
    ArtifactLimits, ArtifactName, ArtifactRecord, ConversationArtifactMeta,
    MAX_ARTIFACT_NAME_BYTES, PutArtifact,
};
pub use commit::CommitReceipt;
pub use error::{
    BackendFailure, ConversationIssue, CorruptionReason, InvalidInput, MAX_NAME_BYTES,
    ResourceLimit, StorageOperation, StoreError,
};
pub use evidence::{MessageEvidence, ToolDisclosure, ToolDisclosures};
pub use history::{
    ConversationInfo, ConversationListing, ConversationPage, ConversationQuery,
    ConversationSnapshot, ConversationVersion, MessageEntry, MessagePage, MessageRef, ReadRequest,
};
pub use identity::{
    ContentRevision, ConversationId, ConversationName, ItemId, OperationId, PageLimit, Revision,
    SegmentId, Sequence,
};
pub use metadata::{ConversationMetadata, SCHEMA_VERSION, SegmentOrigin};
pub use mutation::{
    AppendMessages, CreateConversation, ForkConversation, MessageBoundary, NewMessage,
    RenameConversation, RevertConversation, TransitionConversation,
};
pub use operation::ConversationOperationSource;
pub use provenance::{ExtensionVisibility, MessageProvenance};
pub use service::contract::ConversationsContract;
pub use service::writer::{ConversationWriter, release_after};
pub use store::ConversationStore;
pub use writer::Wait;
