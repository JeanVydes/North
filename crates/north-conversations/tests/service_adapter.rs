//! Adapter oracle: any backend store publishes through the standard
//! adapter, writers are bound to the issuing instance, and foreign
//! writers are rejected before any backend operation runs.

mod common;

use common::FakeStore;
use norte_core::Message;
use north_conversations::{
    AppendMessages, ConversationId, ConversationName, ConversationStore, CreateConversation,
    ItemId, MessageProvenance, NewMessage, OperationId, StoreError, service::adapter::StoreAdapter,
};
use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn wait() -> north_conversations::Wait {
    north_conversations::Wait::new(Duration::from_secs(5))
}

fn text_message(text: &str) -> NewMessage {
    NewMessage {
        id: ItemId::generate(),
        message: Message::user(text),
        provenance: MessageProvenance::User,
        evidence: north_conversations::MessageEvidence::default(),
    }
}

#[test]
fn writer_handles_are_bound_to_the_issuing_adapter() -> Check {
    let first: Arc<dyn ConversationStore<Writer = north_conversations::ConversationWriter>> =
        Arc::new(StoreAdapter::new(FakeStore::new()));
    let second: Arc<dyn ConversationStore<Writer = north_conversations::ConversationWriter>> =
        Arc::new(StoreAdapter::new(FakeStore::new()));
    let id = ConversationId::generate();
    let receipt = first.create(
        CreateConversation {
            id,
            operation_id: OperationId::generate(),
            name: ConversationName::new("planning")?,
            messages: vec![text_message("hello")],
        },
        &wait(),
    )?;
    let mut writer = first.acquire_writer(id, &wait())?.ok_or("missing writer")?;

    // A writer issued by `first` is foreign to `second`: rejected before
    // the backend or the history is touched.
    let foreign = second.append(
        &mut writer,
        AppendMessages {
            operation_id: OperationId::generate(),
            expected: receipt.content_revision,
            messages: vec![text_message("rejected")],
        },
        &wait(),
    );
    assert!(matches!(foreign, Err(StoreError::InvalidWriter)));

    let appended = first.append(
        &mut writer,
        AppendMessages {
            operation_id: OperationId::generate(),
            expected: receipt.content_revision,
            messages: vec![text_message("accepted")],
        },
        &wait(),
    )?;
    assert_eq!(appended.conversation_id, id);
    first.release_writer(writer)?;

    // Release through the wrong adapter is likewise rejected, and the
    // second store never saw the conversation at all.
    let orphan = first.acquire_writer(id, &wait())?.ok_or("missing writer")?;
    assert!(matches!(
        second.release_writer(orphan),
        Err(StoreError::InvalidWriter)
    ));
    assert!(second.get(id, &wait())?.is_none());
    Ok(())
}

#[test]
fn dropped_and_explicitly_released_writers_release_the_backend_once() -> Check {
    let (fake, faults) = FakeStore::with_faults();
    let adapter = StoreAdapter::new(fake);
    let id = ConversationId::generate();
    adapter.create(
        CreateConversation {
            id,
            operation_id: OperationId::generate(),
            name: ConversationName::new("release")?,
            messages: vec![text_message("hello")],
        },
        &wait(),
    )?;

    let writer = adapter
        .acquire_writer(id, &wait())?
        .ok_or("missing writer")?;
    drop(writer);
    assert_eq!(faults.release_calls(), 1);

    let writer = adapter
        .acquire_writer(id, &wait())?
        .ok_or("missing writer")?;
    faults.fail_release(1);
    assert!(adapter.release_writer(writer).is_err());
    assert_eq!(faults.release_calls(), 2);
    Ok(())
}

#[test]
fn adapter_delegates_optional_store_methods() -> Check {
    let (fake, calls) = FakeStore::probe(Some(7));
    let adapted = StoreAdapter::new(fake);
    assert_eq!(adapted.max_segment_records(), Some(7));
    let conversation = ConversationId::generate();
    let item = ItemId::generate();
    let resolved = adapted.find_item(conversation, item, &wait())?;
    assert!(resolved.is_none());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    Ok(())
}
