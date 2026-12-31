//! Public wire contract for the North Conversation standard operations.
//!
//! The canonical remote read returns complete native Norte messages; it is
//! not a text inspection projection. Pagination is snapshot-consistent: the
//! snapshot descriptor returned with one page is supplied unchanged to read
//! later pages, so a later append or a segment transition cannot alter the
//! history already being traversed. The contract links no store, extension
//! host or runtime implementation, so clients consume it independently.

#![expect(
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "Schemars generates the wire schemas for typed boundary DTOs"
)]

mod create;
mod mutate;
mod read;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use create::*;
pub use mutate::*;
pub use read::*;

/// Exact public operation name of conversation creation.
pub const CREATE_NAME: &str = "north.conversations.create";
/// Exact public version of conversation creation.
pub const CREATE_VERSION: &str = "0.2.0";
/// Exact public operation name of conversation listing.
pub const LIST_NAME: &str = "north.conversations.list";
/// Exact public version of conversation listing.
pub const LIST_VERSION: &str = "0.2.0";
/// Exact public operation name of single-conversation lookup.
pub const GET_NAME: &str = "north.conversations.get";
/// Exact public version of single-conversation lookup.
pub const GET_VERSION: &str = "0.2.0";
/// Exact public operation name of conversation reads.
pub const READ_NAME: &str = "north.conversations.read";
/// Exact public version of conversation reads.
pub const READ_VERSION: &str = "0.2.0";
/// Exact public operation name of historical entry resolution.
pub const RESOLVE_NAME: &str = "north.conversations.resolve";
/// Exact public version of historical entry resolution.
pub const RESOLVE_VERSION: &str = "0.2.0";
/// Exact public operation name of conversation rename.
pub const RENAME_NAME: &str = "north.conversations.rename";
/// Exact public version of conversation rename.
pub const RENAME_VERSION: &str = "0.2.0";
/// Exact public operation name of conversation fork.
pub const FORK_NAME: &str = "north.conversations.fork";
/// Exact public version of conversation fork.
pub const FORK_VERSION: &str = "0.2.0";
/// Exact public operation name of conversation revert.
pub const REVERT_NAME: &str = "north.conversations.revert";
/// Exact public version of conversation revert.
pub const REVERT_VERSION: &str = "0.2.0";
/// Exact public operation name of conversation deletion.
pub const DELETE_NAME: &str = "north.conversations.delete";
/// Exact public version of conversation deletion.
pub const DELETE_VERSION: &str = "0.2.0";
/// Default maximum page size for list and read operations.
pub const DEFAULT_LIMIT: usize = 64;
/// Maximum accepted page size for list and read operations.
pub const MAX_LIMIT: usize = 256;
/// Maximum serialized bytes of one complete read response frame, including
/// the RAEP response envelope. The measurement conservatively uses the
/// maximum i64 timestamp width and UUID-length frame identifiers; see
/// `north-conversations` for the exact encoder-side bound.
pub const MAX_READ_BYTES: usize = 256 * 1024;

/// Exact identity of one committed conversation position used to pin
/// pagination across append and segment transitions.
///
/// These fields are the backend-independent snapshot guarantee: `segment`
/// and `through` identify the operative position, `commit` is the opaque
/// integrity/identity token of that position, the two revisions describe
/// whole-conversation and operative-history versions, `record_count` is the
/// retained record accounting used by compaction capacity checks, and
/// `transition_seed_messages` is the number of initial messages introduced by
/// a compaction-like successor. None of these describes a physical file
/// encoding; a backend maps its own snapshot identity onto them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConversationSnapshotWire {
    /// Segment whose operative history is read.
    pub segment: String,
    /// Last committed sequence visible through this snapshot.
    pub through: u64,
    /// Commit digest that fixes the snapshot position.
    pub commit: String,
    /// Whole-conversation revision at the snapshot.
    pub revision: u64,
    /// Operative-history revision at the snapshot.
    pub content_revision: u64,
    /// Total committed records persisted in the segment at the snapshot.
    #[serde(default)]
    pub record_count: u64,
    /// Seed messages committed by an initial compaction transition.
    #[serde(default)]
    pub transition_seed_messages: u64,
}

/// Explicit persisted visibility of an extension-originated entry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionVisibilityWire {
    /// Body may be shown attributed to the extension.
    UserVisible,
    /// Show only a brief activity indicator without exposing the body.
    ActivityOnly,
    /// Keep hidden from user-visible transcripts.
    #[default]
    Internal,
}

/// Semantic application origin of one committed message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MessageProvenanceWire {
    /// Input authored by a human user.
    User,
    /// Output generated by a model.
    Model,
    /// Input or result originated by an extension with explicit visibility.
    Extension {
        /// Host-authenticated provider extension identity.
        extension: String,
        /// Explicit persisted visibility policy (defaults fail-closed to `internal`).
        #[serde(default)]
        visibility: ExtensionVisibilityWire,
    },
}

/// One committed conversation entry carrying the complete native Norte
/// message. Continuity tokens are withheld by the shared remote exposure
/// policy; every part kind, part order, role and message origin is preserved.
/// The evidence disposition is explicit: a stored continuity proof is
/// reported as withheld (never transmitted), while safe tool-disclosure
/// metadata is projected typedly.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EntryWire {
    /// Committed sequence position inside the segment.
    pub sequence: u64,
    /// Segment containing this entry.
    pub segment: String,
    /// Stable item identity of the stored message record.
    pub item: String,
    /// Complete native Norte message (continuity tokens withheld).
    #[schemars(with = "std::collections::BTreeMap<String, serde_json::Value>")]
    pub message: norte_core::Message,
    /// Semantic application origin.
    pub provenance: MessageProvenanceWire,
    /// Explicit evidence disposition for this entry.
    pub evidence: EntryEvidenceWire,
}

/// Evidence disposition of one committed entry.
///
/// Continuity proofs are host-internal replay authority and are never
/// returned; `continuity_withheld` makes their presence explicit so a
/// reader never mistakes this message read for full longitudinal evidence
/// recovery. Tool disclosures are safe provenance metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EntryEvidenceWire {
    /// A continuity proof was stored and is withheld from remote exposure.
    pub continuity_withheld: bool,
    /// Original tool identities recorded for tool results in this entry.
    pub tool_disclosures: Vec<ToolDisclosureWire>,
}

/// Original identity of one disclosed tool result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToolDisclosureWire {
    /// Native call identity.
    pub call: String,
    /// Original provider identity, or none for a locally generated error.
    pub tool: Option<ToolReferenceWire>,
}

/// Extension provenance and local name of a disclosed tool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToolReferenceWire {
    /// Publishing extension identity.
    pub extension: String,
    /// Local tool name inside that extension.
    pub name: String,
}

/// One unchanged logical modification receipt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConversationReceiptWire {
    /// Identity of the logical operation.
    pub operation: String,
    /// Conversation that changed.
    pub conversation: String,
    /// Segment the receipt is anchored to.
    pub segment: String,
    /// Resulting whole-conversation revision.
    pub revision: u64,
    /// Resulting operative-history revision.
    pub content_revision: u64,
    /// Commit timestamp (RFC 3339 UTC).
    pub committed_at: String,
}

/// Boundary selector when copying a message prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MessageBoundaryWire {
    /// Include the selected message.
    Through,
    /// Exclude the selected message.
    Before,
}

/// One listed conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConversationWire {
    /// Conversation identifier.
    pub conversation: String,
    /// Effective name when the conversation is readable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Whether the entry was isolated as unavailable.
    #[serde(default)]
    pub unavailable: bool,
}

/// Identity of one message record, used to address historical entries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MessageReferenceWire {
    /// Conversation the message belongs to.
    pub conversation: String,
    /// Segment containing the message.
    pub segment: String,
    /// Stable item identity.
    pub item: String,
}
