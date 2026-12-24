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

pub mod commit;
pub mod error;
pub mod evidence;
pub mod history;
pub mod identity;
pub mod metadata;
pub mod mutation;
pub mod operation;
pub mod provenance;
pub mod record;
pub mod service;
pub mod store;
pub mod writer;

pub use commit::{Commit, CommitKind, CommitReceipt};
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
pub use provenance::MessageProvenance;
pub use record::{ConversationItem, ConversationRecord};
pub use service::contract::ConversationsContract;
pub use service::writer::ConversationWriter;
pub use store::ConversationStore;
pub use writer::Wait;
