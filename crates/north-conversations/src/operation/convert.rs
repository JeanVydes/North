//! Typed conversions between the semantic conversation model and the
//! stable remote contract. The canonical remote read returns full native
//! Norte messages; only continuity tokens are withheld.

use crate::contract::{
    ConversationReceiptWire, ConversationSnapshotWire, EntryEvidenceWire, EntryWire,
    ExtensionVisibilityWire, MessageBoundaryWire, MessageProvenanceWire, ToolDisclosureWire,
    ToolReferenceWire,
};
use crate::{
    CommitReceipt, ContentRevision, ConversationId, ConversationSnapshot, ConversationVersion,
    ExtensionVisibility, ItemId, MessageEntry, MessageProvenance, Revision, SegmentId, Sequence,
};
use norte_core::Digest;
use north_operation_api::RuntimeError;
use std::str::FromStr;

/// Serializes a snapshot for pagination pinning.
pub(super) fn snapshot_to_wire(snapshot: &ConversationSnapshot) -> ConversationSnapshotWire {
    ConversationSnapshotWire {
        segment: snapshot.segment_id.to_string(),
        through: snapshot.through.get(),
        commit: snapshot.commit_digest.to_string(),
        revision: snapshot.version.revision.get(),
        content_revision: snapshot.version.content_revision.get(),
        record_count: snapshot.record_count,
        transition_seed_messages: snapshot.transition_seed_messages,
    }
}

/// Restores the exact snapshot a client pinned on an earlier page.
///
/// # Errors
/// Returns `InvalidIdentifier` for malformed segment or digest text.
pub(super) fn snapshot_from_wire(
    conversation: ConversationId,
    wire: &ConversationSnapshotWire,
) -> Result<ConversationSnapshot, RuntimeError> {
    let segment_id =
        SegmentId::from_str(&wire.segment).map_err(|_| RuntimeError::InvalidIdentifier)?;
    let commit_digest =
        Digest::from_str(&wire.commit).map_err(|_| RuntimeError::InvalidIdentifier)?;
    Ok(ConversationSnapshot {
        conversation_id: conversation,
        segment_id,
        version: ConversationVersion {
            revision: Revision::new(wire.revision),
            content_revision: ContentRevision::new(wire.content_revision),
        },
        through: Sequence::new(wire.through),
        commit_digest,
        record_count: wire.record_count,
        transition_seed_messages: wire.transition_seed_messages,
    })
}

fn provenance_to_wire(provenance: &MessageProvenance) -> MessageProvenanceWire {
    match provenance {
        MessageProvenance::User => MessageProvenanceWire::User,
        MessageProvenance::Model => MessageProvenanceWire::Model,
        MessageProvenance::Extension {
            extension,
            visibility,
        } => MessageProvenanceWire::Extension {
            extension: extension.as_str().to_owned(),
            visibility: match visibility {
                ExtensionVisibility::UserVisible => ExtensionVisibilityWire::UserVisible,
                ExtensionVisibility::ActivityOnly => ExtensionVisibilityWire::ActivityOnly,
                ExtensionVisibility::Internal => ExtensionVisibilityWire::Internal,
            },
        },
    }
}

/// Converts one stored message entry to the canonical remote entry.
pub(super) fn entry_to_wire(entry: &MessageEntry) -> EntryWire {
    let tool_disclosures = entry
        .evidence
        .disclosures
        .iter()
        .map(|disclosure| ToolDisclosureWire {
            call: disclosure.call.to_string(),
            tool: disclosure.tool.as_ref().map(|tool| ToolReferenceWire {
                extension: tool.extension.as_str().to_owned(),
                name: tool.name.as_str().to_owned(),
            }),
        })
        .collect();
    EntryWire {
        sequence: entry.sequence.get(),
        segment: entry.reference.segment_id.to_string(),
        item: entry.reference.item_id.to_string(),
        message: north_domain::expose_message(&entry.message),
        provenance: provenance_to_wire(&entry.provenance),
        evidence: EntryEvidenceWire {
            continuity_withheld: entry.evidence.continuity.is_some(),
            tool_disclosures,
        },
    }
}

/// Converts one logical modification receipt to the stable remote shape.
pub(super) fn receipt_to_wire(receipt: &CommitReceipt) -> ConversationReceiptWire {
    ConversationReceiptWire {
        operation: receipt.operation_id.to_string(),
        conversation: receipt.conversation_id.to_string(),
        segment: receipt.segment_id.to_string(),
        revision: receipt.revision.get(),
        content_revision: receipt.content_revision.get(),
        committed_at: receipt.committed_at.to_string(),
    }
}

/// Converts the boundary selector to the semantic enum.
pub(super) fn boundary_from_wire(boundary: MessageBoundaryWire) -> crate::MessageBoundary {
    match boundary {
        MessageBoundaryWire::Through => crate::MessageBoundary::Through,
        MessageBoundaryWire::Before => crate::MessageBoundary::Before,
    }
}

/// Parses the item identity of a message reference.
///
/// # Errors
/// Returns `InvalidIdentifier` for malformed item identities.
pub(super) fn item_from_wire(item: &str) -> Result<ItemId, RuntimeError> {
    ItemId::from_str(item).map_err(|_| RuntimeError::InvalidIdentifier)
}

/// Parses a segment identity.
///
/// # Errors
/// Returns `InvalidIdentifier` for malformed segment identities.
pub(super) fn segment_from_wire(segment: &str) -> Result<SegmentId, RuntimeError> {
    SegmentId::from_str(segment).map_err(|_| RuntimeError::InvalidIdentifier)
}
