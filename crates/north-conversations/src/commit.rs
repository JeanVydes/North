//! Confirmation of one committed logical modification.

use crate::identity::{ContentRevision, ConversationId, OperationId, Revision, SegmentId};
use jiff::Timestamp;

/// Confirmation of one committed logical modification.
///
/// Reconstruction from the stored commit yields exactly this receipt. The
/// physical representation of a commit (records, digests, line framing)
/// belongs to each backend implementation, not to this contract.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitReceipt {
    /// Operation that committed.
    pub operation_id: OperationId,
    /// Conversation that changed.
    pub conversation_id: ConversationId,
    /// Segment the receipt is anchored to; for a transition, the successor.
    pub segment_id: SegmentId,
    /// Resulting conversation revision.
    pub revision: Revision,
    /// Resulting content revision.
    pub content_revision: ContentRevision,
    /// Commit timestamp.
    pub committed_at: Timestamp,
}
