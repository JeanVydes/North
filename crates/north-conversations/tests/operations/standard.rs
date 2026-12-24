//! Sequential standard conversation operation walk.

use super::message::assert_rich_entry;
use super::support::{
    Check, OPS, attach_service, contract, exchange, invoke, invoke_raw, invoke_raw_with,
    invoke_with,
};
use north_conversations::{
    ConversationId, ConversationStore, ConversationWriter, ItemId, MessageEvidence,
    MessageProvenance, NewMessage, OperationId, Wait,
};
use north_conversations_contract::{
    CreateConversationInput, DeleteConversationInput, DeleteConversationOutput,
    ForkConversationInput, ForkConversationOutput, GetConversationInput, GetConversationOutput,
    ListConversationsInput, ListConversationsOutput, MessageBoundaryWire, ReadConversationInput,
    ReadConversationOutput, RenameConversationInput, RenameConversationOutput,
    ResolveConversationInput, ResolveConversationOutput, RevertConversationInput,
    RevertConversationOutput,
};
use north_domain::{
    DiscoverRequest, Domain, InvocationId, Negotiate, NorthDomain, OperationDescriptor, Request,
    Response,
};
use raep_client::Client;
use raep_net::Endpoint;
use std::{sync::Arc, time::Duration};

#[allow(
    clippy::too_many_lines,
    reason = "one sequential end-to-end protocol walk covers all standard operations"
)]
pub(super) async fn exercise(
    endpoint: Endpoint,
    seeded: ConversationId,
    store: Arc<dyn ConversationStore<Writer = ConversationWriter>>,
) -> Check {
    let offer = Negotiate {
        client: north_domain::ClientId::generate(),
        domain: NorthDomain::identity()?,
        capabilities: vec![],
    };
    let mut client = Client::connect(endpoint.websocket::<NorthDomain>().await?, offer, 16).await?;
    let Response::Discovery(catalog) =
        exchange(&mut client, Request::Discover(DiscoverRequest {})).await?
    else {
        return Err("missing discovery".into());
    };
    let names: Vec<&str> = catalog
        .operations
        .iter()
        .map(|op: &OperationDescriptor| op.id.name.as_str())
        .collect();
    for expected in OPS {
        assert!(names.contains(&expected), "{names:?} missing {expected}");
    }
    let binding = attach_service(&mut client).await?;

    let created: north_conversations_contract::CreateConversationOutput = invoke(
        &mut client,
        &binding,
        &contract("north.conversations.create")?,
        CreateConversationInput {
            name: "demo".to_owned(),
        },
    )
    .await?;
    assert_eq!(created.name, "demo");
    assert_ne!(created.conversation.parse::<ConversationId>()?, seeded);
    let got: GetConversationOutput = invoke(
        &mut client,
        &binding,
        &contract("north.conversations.get")?,
        GetConversationInput {
            conversation: created.conversation.clone(),
        },
    )
    .await?;
    assert_eq!(got.name, "demo");
    assert_eq!(got.content_revision, 0);

    // RAEP admission retention makes an exact retry return the original
    // conversation instead of creating another one; conflicting content under
    // the same invocation is rejected.
    let retry_invocation = InvocationId::generate();
    let first_retry: north_conversations_contract::CreateConversationOutput = invoke_with(
        &mut client,
        &binding,
        &contract("north.conversations.create")?,
        retry_invocation.clone(),
        CreateConversationInput {
            name: "idempotent".to_owned(),
        },
    )
    .await?;
    let replayed: north_conversations_contract::CreateConversationOutput = invoke_with(
        &mut client,
        &binding,
        &contract("north.conversations.create")?,
        retry_invocation.clone(),
        CreateConversationInput {
            name: "idempotent".to_owned(),
        },
    )
    .await?;
    assert_eq!(first_retry.conversation, replayed.conversation);
    assert!(matches!(
        invoke_raw_with(
            &mut client,
            &binding,
            &contract("north.conversations.create")?,
            retry_invocation,
            CreateConversationInput {
                name: "different".to_owned(),
            },
        )
        .await?,
        Response::Rejected(_)
    ));

    let listed: ListConversationsOutput = invoke(
        &mut client,
        &binding,
        &contract("north.conversations.list")?,
        ListConversationsInput {
            after: None,
            limit: None,
        },
    )
    .await?;
    assert_eq!(listed.conversations.len(), 3);

    let read: ReadConversationOutput = invoke(
        &mut client,
        &binding,
        &contract("north.conversations.read")?,
        ReadConversationInput {
            conversation: seeded.to_string(),
            snapshot: None,
            after: None,
            limit: Some(2),
        },
    )
    .await?;
    assert_eq!(read.entries.len(), 2);
    let first = read.entries.first().ok_or("missing entry")?;
    assert!(matches!(
        first.message.parts.first(),
        Some(north_domain::Part::Text(part)) if part.text == "one"
    ));
    let second = read.entries.get(1).ok_or("missing rich entry")?;
    assert_rich_entry(second)?;
    let cursor = read.entries.last().ok_or("missing entry")?.sequence;
    // An append between pages must not leak into the pinned snapshot.
    let mut writer = store
        .acquire_writer(seeded, &Wait::new(Duration::from_secs(5)))
        .map_err(|error| format!("{error:?}"))?
        .ok_or("missing writer")?;
    let appended = store.append(
        &mut writer,
        north_conversations::AppendMessages {
            operation_id: OperationId::generate(),
            expected: north_conversations::ContentRevision::new(read.snapshot.content_revision),
            messages: vec![NewMessage {
                id: ItemId::generate(),
                message: norte_core::Message::user("late"),
                provenance: MessageProvenance::User,
                evidence: MessageEvidence::default(),
            }],
        },
        &Wait::new(Duration::from_secs(5)),
    );
    store
        .release_writer(writer)
        .map_err(|error| format!("{error:?}"))?;
    appended.map_err(|error| format!("{error:?}"))?;
    let second_page: ReadConversationOutput = invoke(
        &mut client,
        &binding,
        &contract("north.conversations.read")?,
        ReadConversationInput {
            conversation: seeded.to_string(),
            snapshot: Some(read.snapshot.clone()),
            after: Some(cursor),
            limit: Some(2),
        },
    )
    .await?;
    assert_eq!(second_page.entries.len(), 1);
    assert!(matches!(
        second_page.entries.first().and_then(|entry| entry.message.parts.first()),
        Some(north_domain::Part::Text(part)) if part.text == "three"
    ));
    let fresh: ReadConversationOutput = invoke(
        &mut client,
        &binding,
        &contract("north.conversations.read")?,
        ReadConversationInput {
            conversation: seeded.to_string(),
            snapshot: None,
            after: None,
            limit: None,
        },
    )
    .await?;
    assert_eq!(fresh.entries.len(), 4);
    let resolved: ResolveConversationOutput = invoke(
        &mut client,
        &binding,
        &contract("north.conversations.resolve")?,
        ResolveConversationInput {
            conversation: seeded.to_string(),
            segment: first.segment.clone(),
            item: first.item.clone(),
        },
    )
    .await?;
    assert_eq!(resolved.entry.as_ref(), Some(first));

    let renamed: RenameConversationOutput = invoke(
        &mut client,
        &binding,
        &contract("north.conversations.rename")?,
        RenameConversationInput {
            conversation: created.conversation.clone(),
            name: "renamed".to_owned(),
        },
    )
    .await?;
    assert_eq!(renamed.receipt.conversation, created.conversation);
    assert_eq!(renamed.receipt.content_revision, 0);

    let fork: ForkConversationOutput = invoke(
        &mut client,
        &binding,
        &contract("north.conversations.fork")?,
        ForkConversationInput {
            conversation: seeded.to_string(),
            segment: first.segment.clone(),
            item: first.item.clone(),
            boundary: MessageBoundaryWire::Through,
            name: "copy".to_owned(),
        },
    )
    .await?;
    let fork_id = fork.conversation.parse::<ConversationId>()?;
    assert_ne!(fork_id, seeded);
    let fork_read: ReadConversationOutput = invoke(
        &mut client,
        &binding,
        &contract("north.conversations.read")?,
        ReadConversationInput {
            conversation: fork.conversation.clone(),
            snapshot: None,
            after: None,
            limit: None,
        },
    )
    .await?;
    assert_eq!(fork_read.entries.len(), 1);

    let fork_entry = fork_read.entries.first().ok_or("missing fork entry")?;
    let reverted: RevertConversationOutput = invoke(
        &mut client,
        &binding,
        &contract("north.conversations.revert")?,
        RevertConversationInput {
            conversation: fork.conversation.clone(),
            expected_content_revision: fork_read.snapshot.content_revision,
            segment: fork_entry.segment.clone(),
            item: fork_entry.item.clone(),
            boundary: MessageBoundaryWire::Before,
        },
    )
    .await?;
    assert_eq!(reverted.receipt.conversation, fork.conversation);

    let deleted: DeleteConversationOutput = invoke(
        &mut client,
        &binding,
        &contract("north.conversations.delete")?,
        DeleteConversationInput {
            conversation: created.conversation.clone(),
            expected_content_revision: got.content_revision,
        },
    )
    .await?;
    assert_eq!(deleted.conversation, created.conversation);
    assert!(matches!(
        invoke_raw(
            &mut client,
            &binding,
            &contract("north.conversations.get")?,
            GetConversationInput {
                conversation: created.conversation.clone(),
            },
        )
        .await?,
        Response::Rejected(_)
    ));
    client.shutdown().await?;
    Ok(())
}
