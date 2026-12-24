//! Read-page budget, snapshot pinning and native-message output oracles.

use super::*;
use crate::{
    MessageEntry, MessageEvidence, MessagePage, MessageProvenance, MessageRef, SegmentId, Sequence,
};
use norte_core::{Digest, Message, Part, Role, TextPart};
use north_conversations_contract::{MAX_READ_BYTES, MessageProvenanceWire, ReadConversationOutput};

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn snapshot(conversation: ConversationId) -> ConversationSnapshot {
    ConversationSnapshot {
        conversation_id: conversation,
        segment_id: SegmentId::root(conversation),
        version: crate::ConversationVersion {
            revision: crate::Revision::new(1),
            content_revision: crate::ContentRevision::new(1),
        },
        through: Sequence::new(1),
        commit_digest: Digest::of(b"snapshot"),
        record_count: 2,
        transition_seed_messages: 0,
    }
}

fn entry(conversation: ConversationId, sequence: u64, text: &str) -> MessageEntry {
    MessageEntry {
        reference: MessageRef {
            conversation_id: conversation,
            segment_id: SegmentId::root(conversation),
            item_id: crate::ItemId::generate(),
        },
        sequence: Sequence::new(sequence),
        message: Message::new(Role::Assistant, vec![Part::Text(TextPart::new(text))]),
        provenance: MessageProvenance::Model,
        evidence: MessageEvidence::default(),
    }
}

fn response_for(
    conversation: ConversationId,
    snap: &ConversationSnapshot,
    entry: &MessageEntry,
) -> ReadConversationOutput {
    ReadConversationOutput {
        conversation: conversation.to_string(),
        snapshot: snapshot_to_wire(snap),
        entries: vec![entry_to_wire(entry)],
        next: None,
    }
}

#[test]
fn budget_counts_complete_frame_and_final_next_before_accepting() -> Check {
    let conversation = ConversationId::generate();
    let snap = snapshot(conversation);
    let probe_entry = entry(conversation, 0, "");
    let probe = response_for(conversation, &snap, &probe_entry);
    let envelope = envelope_overhead()?;
    let target = MAX_READ_BYTES
        .saturating_sub(envelope)
        .saturating_sub(serialized_len(&probe)?);
    let largest_without_next = "x".repeat(target);
    let probe_largest = response_for(
        conversation,
        &snap,
        &entry(conversation, 0, &largest_without_next),
    );
    assert_eq!(serialized_len(&probe_largest)? + envelope, MAX_READ_BYTES);
    let mut pinned = probe_largest.clone();
    pinned.next = Some(0);
    assert!(serialized_len(&pinned)? + envelope > MAX_READ_BYTES);

    // With a second entry in the backend page, the first entry's response
    // must include `next: 0`; it no longer fits, and since it is the first
    // entry of the page the read is rejected explicitly rather than returning
    // an over-budget frame or truncating content.
    let page = MessagePage {
        entries: vec![
            entry(conversation, 0, &largest_without_next),
            entry(conversation, 1, "second"),
        ],
        next: None,
    };
    assert!(matches!(
        read_page(conversation, &snap, &page),
        Err(RuntimeError::Conflict { .. })
    ));
    Ok(())
}

#[test]
fn read_page_stops_before_an_entry_that_does_not_fit_and_reports_next() -> Check {
    let conversation = ConversationId::generate();
    let snap = snapshot(conversation);
    let large = "x".repeat(MAX_READ_BYTES);
    let page = MessagePage {
        entries: vec![
            entry(conversation, 0, "small"),
            entry(conversation, 1, &large),
        ],
        next: None,
    };
    let InvocationOutcome::Returned(output) = read_page(conversation, &snap, &page)? else {
        return Err("expected returned output".into());
    };
    assert_eq!(output.entries.len(), 1);
    assert_eq!(output.next, Some(0));
    assert_eq!(
        output.entries.first().map(|entry| entry.provenance.clone()),
        Some(MessageProvenanceWire::Model)
    );
    assert!(serialized_len(&output)? + envelope_overhead()? <= MAX_READ_BYTES);
    Ok(())
}

#[test]
fn read_page_rejects_a_single_entry_that_cannot_fit() {
    let conversation = ConversationId::generate();
    let snap = snapshot(conversation);
    let page = MessagePage {
        entries: vec![entry(conversation, 0, &"x".repeat(MAX_READ_BYTES))],
        next: None,
    };
    assert!(matches!(
        read_page(conversation, &snap, &page),
        Err(RuntimeError::Conflict { .. })
    ));
}

#[test]
fn page_limit_bounds_are_kept() {
    assert!(page_limit(Some(0)).is_err());
    assert!(page_limit(Some(257)).is_err());
    assert!(page_limit(Some(256)).is_ok());
}
