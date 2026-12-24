//! Read-page budget and snapshot-pinned output oracles.

use super::*;
use crate::{
    MessageEntry, MessageEvidence, MessagePage, MessageProvenance, MessageRef, SegmentId, Sequence,
};
use norte_core::{Digest, Message, Part, Role, TextPart};
use north_conversations_contract::{
    EntryWire, MAX_READ_BYTES, MessageProvenanceWire, ReadConversationOutput,
};
use std::num::NonZeroUsize;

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

fn empty_response(
    conversation: ConversationId,
    snap: &ConversationSnapshot,
) -> ReadConversationOutput {
    ReadConversationOutput {
        conversation: conversation.to_string(),
        snapshot: snapshot_to_wire(snap),
        entries: Vec::new(),
        next: None,
    }
}

#[test]
fn budget_counts_the_complete_serialized_response() -> Check {
    let conversation = ConversationId::generate();
    let snap = snapshot(conversation);
    let empty = empty_response(conversation, &snap);
    let empty_len = serde_json::to_vec(&empty)?.len();
    assert!(fits_response(&empty));
    // The text itself is smaller than MAX_READ_BYTES in both cases, but the
    // second response exceeds the budget only once the envelope, snapshot,
    // entry identity and JSON structure are counted too.
    let under = "x".repeat(
        MAX_READ_BYTES
            .saturating_sub(empty_len)
            .saturating_sub(1024),
    );
    let mut ok = empty.clone();
    ok.entries.push(EntryWire {
        sequence: 0,
        segment: SegmentId::root(conversation).to_string(),
        item: crate::ItemId::generate().to_string(),
        message: Message::new(Role::Assistant, vec![Part::Text(TextPart::new(under))]),
        provenance: MessageProvenanceWire::Model,
    });
    assert!(fits_response(&ok));
    assert!(serde_json::to_vec(&ok)?.len() <= MAX_READ_BYTES);
    let over = "x".repeat(MAX_READ_BYTES.saturating_sub(empty_len));
    let mut too_big = empty;
    too_big.entries.push(EntryWire {
        sequence: 0,
        segment: SegmentId::root(conversation).to_string(),
        item: crate::ItemId::generate().to_string(),
        message: Message::new(Role::Assistant, vec![Part::Text(TextPart::new(over))]),
        provenance: MessageProvenanceWire::Model,
    });
    assert!(!fits_response(&too_big));
    assert!(serde_json::to_vec(&too_big)?.len() > MAX_READ_BYTES);
    Ok(())
}

#[test]
fn read_page_stops_before_an_entry_that_does_not_fit() -> Check {
    let conversation = ConversationId::generate();
    let snap = snapshot(conversation);
    let small = "x".repeat(MAX_READ_BYTES);
    let page = MessagePage {
        entries: vec![
            entry(conversation, 0, "small"),
            entry(conversation, 1, &small),
        ],
        next: None,
    };
    let InvocationOutcome::Returned(output) = read_page(conversation, &snap, &page)? else {
        return Err("expected returned output".into());
    };
    assert_eq!(output.entries.len(), 1);
    assert_eq!(output.next, Some(0));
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
    let _ = NonZeroUsize::MIN;
    assert!(page_limit(Some(0)).is_err());
    assert!(page_limit(Some(257)).is_err());
    assert!(page_limit(Some(256)).is_ok());
}
