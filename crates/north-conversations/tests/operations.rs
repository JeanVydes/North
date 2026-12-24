//! Standard remote conversation operations over the real daemon/client
//! carrier, served by an in-memory test backend through the standard
//! adapter. The wire contract is the North standard; the backend is an
//! interchangeable test fixture, never part of the contract.
#![cfg(target_os = "linux")]
#![allow(
    clippy::disallowed_types,
    reason = "wire test compares the canonical JSON arguments produced by the model"
)]

mod common;

use common::FakeStore;
use norte_core::{
    ContinuityAdapter, GenerationCapabilities, Model, ModelId, ModelRef, ModelRequest, ModelStream,
    ProviderId, no_continuity::NoContinuity,
};
use north_conversations::{
    ConversationId, ConversationName, ConversationOperationSource, ConversationStore,
    ConversationWriter, CreateConversation, ItemId, MessageEvidence, MessageProvenance, NewMessage,
    OperationId, Wait, service::adapter::StoreAdapter,
};
use north_conversations_contract::{
    CreateConversationInput, DeleteConversationInput, DeleteConversationOutput,
    ForkConversationInput, ForkConversationOutput, GetConversationInput, GetConversationOutput,
    ListConversationsInput, ListConversationsOutput, MessageBoundaryWire, ReadConversationInput,
    ReadConversationOutput, RenameConversationInput, RenameConversationOutput,
    ResolveConversationInput, ResolveConversationOutput, RevertConversationInput,
    RevertConversationOutput,
};
use north_daemon::{RuntimeSettings, run};
use north_domain::{
    AttachAccess, AttachRequest, Attachment, DiscoverRequest, Domain, Envelope, ErrorCode, Frame,
    FrameId, InvocationId, InvocationOutcome, InvokeRequest, Negotiate, NorthDomain,
    NorthSessionTarget, OperationContractId, OperationDescriptor, Request, ResourceRef, Response,
    SessionTarget, StandardErrorCode,
};
use north_operation_api::{
    Admission, Behavior, InvocationView, OperationRegistrar, OperationRegistry, RuntimeError,
    Scope, ScopeCheck, StandardScope,
};
use north_runtime::{Owner, PrincipalId, ScopeId};
use raep_client::Client;
use raep_net::{Endpoint, NetworkCarrier};
use raep_ports::BoxFuture;
use serde::{Serialize, de::DeserializeOwned};
use std::{any::Any, net::SocketAddr, num::NonZeroUsize, sync::Arc, time::Duration};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;
const TOKEN: &str = "loopback-test-conversation-operations-0001";
const OPS: [&str; 9] = [
    "north.conversations.create",
    "north.conversations.list",
    "north.conversations.get",
    "north.conversations.read",
    "north.conversations.resolve",
    "north.conversations.rename",
    "north.conversations.fork",
    "north.conversations.revert",
    "north.conversations.delete",
];

struct Idle(ModelRef, GenerationCapabilities);

#[async_trait::async_trait]
impl Model for Idle {
    fn reference(&self) -> &ModelRef {
        &self.0
    }
    fn capabilities(&self) -> &GenerationCapabilities {
        &self.1
    }
    fn continuity(&self) -> &dyn ContinuityAdapter {
        &NoContinuity
    }
    async fn stream(&self, _: ModelRequest) -> norte_core::Result<ModelStream> {
        Ok(Box::pin(futures_util::stream::empty()))
    }
}

/// Test admission: run supervised work inline. Production admission and
/// settlement are owned by the daemon composition, not by handlers.
struct DirectAdmission;

impl Admission for DirectAdmission {
    fn admit(
        &self,
        _invocation: InvocationView,
        _cancellation: CancellationToken,
        work: BoxFuture<'static, Box<dyn Any + Send>>,
    ) -> BoxFuture<'static, Result<Box<dyn Any + Send>, RuntimeError>> {
        Box::pin(async move { Ok(work.await) })
    }
}

fn contract(name: &str) -> Check<OperationContractId> {
    Ok(OperationContractId {
        name: name.parse()?,
        version: "0.1.0".parse()?,
    })
}

fn registry(
    store: Arc<dyn ConversationStore<Writer = ConversationWriter>>,
) -> Check<OperationRegistry> {
    let mut registry = OperationRegistry::new(9, 16_384, 16_384);
    let mut registrar =
        OperationRegistrar::new(&mut registry, Behavior::new(Arc::new(DirectAdmission)));
    let source = ConversationOperationSource::standard(store)?;
    source.register(&mut registrar)?;
    if registrar.failed() {
        return Err("conversation operation registration failed".into());
    }
    Ok(registry)
}

fn permits(check: &ScopeCheck) -> bool {
    match (&check.scope, &check.resource) {
        (Scope::Standard(StandardScope::Discover), ResourceRef::Server) => true,
        (Scope::Extension(name), ResourceRef::Session(_)) => OPS.contains(&name.as_str()),
        _ => false,
    }
}

async fn exchange(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    request: Request,
) -> Check<Response> {
    let id = client
        .send(Envelope::new(FrameId::generate(), 0, (), request))
        .await?;
    let Frame::Response(response) = client.receive().await?.ok_or("no reply")?.frame else {
        return Err("not a response".into());
    };
    assert_eq!(id, response.header.metadata.request);
    Ok(response.message)
}

#[derive(Serialize)]
struct Call<'a, I> {
    attachment: &'a north_domain::AttachmentId,
    invocation: InvocationId,
    contract: &'a OperationContractId,
    resource: ResourceRef,
    input: I,
}

async fn invoke_raw<I: Serialize>(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    binding: &Attachment,
    contract: &OperationContractId,
    input: I,
) -> Check<Response> {
    invoke_raw_with(client, binding, contract, InvocationId::generate(), input).await
}

async fn invoke_raw_with<I: Serialize>(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    binding: &Attachment,
    contract: &OperationContractId,
    invocation: InvocationId,
    input: I,
) -> Check<Response> {
    let wire = serde_json::to_vec(&Call {
        attachment: &binding.attachment,
        invocation,
        contract,
        resource: ResourceRef::Session(binding.session.clone()),
        input,
    })?;
    let request: InvokeRequest = serde_json::from_slice(&wire)?;
    exchange(client, Request::Invoke(request)).await
}

async fn invoke<O: DeserializeOwned, I: Serialize>(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    binding: &Attachment,
    contract: &OperationContractId,
    input: I,
) -> Check<O> {
    let response = invoke_raw(client, binding, contract, input).await?;
    let Response::Invoked(InvocationOutcome::Returned(value)) = response else {
        return Err(format!(
            "expected returned invocation for {}: {}",
            contract.name,
            serde_json::to_string(&response)?
        )
        .into());
    };
    let bytes = serde_json::to_vec(&value)?;
    Ok(serde_json::from_slice(&bytes)?)
}

async fn invoke_with<O: DeserializeOwned, I: Serialize>(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    binding: &Attachment,
    contract: &OperationContractId,
    invocation: InvocationId,
    input: I,
) -> Check<O> {
    let Response::Invoked(InvocationOutcome::Returned(value)) =
        invoke_raw_with(client, binding, contract, invocation, input).await?
    else {
        return Err("expected returned invocation".into());
    };
    let bytes = serde_json::to_vec(&value)?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn seed(service: &dyn ConversationStore<Writer = ConversationWriter>) -> Check<ConversationId> {
    let id = ConversationId::generate();
    service.create(
        CreateConversation {
            id,
            operation_id: OperationId::generate(),
            name: ConversationName::new("seeded")?,
            messages: vec![
                NewMessage {
                    id: ItemId::generate(),
                    message: norte_core::Message::user("one"),
                    provenance: MessageProvenance::User,
                    evidence: MessageEvidence::default(),
                },
                NewMessage {
                    id: ItemId::generate(),
                    message: common::rich_message()?,
                    provenance: MessageProvenance::Model,
                    evidence: MessageEvidence::default(),
                },
                NewMessage {
                    id: ItemId::generate(),
                    message: norte_core::Message::user("three"),
                    provenance: MessageProvenance::User,
                    evidence: MessageEvidence::default(),
                },
            ],
        },
        &Wait::new(Duration::from_secs(5)),
    )?;
    Ok(id)
}

fn seeded_store() -> Check<(
    Arc<dyn ConversationStore<Writer = ConversationWriter>>,
    ConversationId,
)> {
    let store = Arc::new(StoreAdapter::new(FakeStore::new()));
    let service: Arc<dyn ConversationStore<Writer = ConversationWriter>> = store;
    let id = seed(service.as_ref())?;
    Ok((service, id))
}

async fn attach_service(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
) -> Check<Attachment> {
    let Response::Attached(binding) = exchange(
        client,
        Request::Attach(AttachRequest {
            target: SessionTarget::Create(NorthSessionTarget::Service),
            access: AttachAccess::AcquireController,
            invocation: InvocationId::generate(),
            after: None,
        }),
    )
    .await?
    else {
        return Err("expected session".into());
    };
    Ok(binding)
}

#[allow(
    clippy::too_many_lines,
    reason = "one sequential end-to-end protocol walk covers all standard operations"
)]
async fn exercise(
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
    let expected_args: serde_json::Value = serde_json::from_str("{\"n\":2}")?;
    let expected_structured: serde_json::Value = serde_json::from_str("{\"ok\":true}")?;
    let second = read.entries.get(1).ok_or("missing rich entry")?;
    assert_eq!(second.message.parts.len(), 9);
    assert!(matches!(
        second.message.parts.first(),
        Some(north_domain::Part::Text(part))
            if part.text == "rich"
                && part.citations.len() == 1
                && part.continuity.is_none()
    ));
    assert!(matches!(
        second.message.parts.get(1),
        Some(north_domain::Part::Reasoning(part))
            if part.text == "why" && part.continuity.is_none()
    ));
    assert!(matches!(
        second.message.parts.get(2),
        Some(north_domain::Part::Media(_))
    ));
    assert!(matches!(
        second.message.parts.get(3),
        Some(north_domain::Part::ToolCall(part))
            if part.name.as_str() == "calc"
                && part.arguments == expected_args
                && part.continuity.is_none()
    ));
    assert!(matches!(
        second.message.parts.get(4),
        Some(north_domain::Part::ToolResult(part))
            if part.parts.len() == 1
                && matches!(part.parts.first(), Some(north_domain::Part::Media(_)))
                && part.structured.as_ref() == Some(&expected_structured)
    ));
    assert!(matches!(
        second.message.parts.get(5),
        Some(north_domain::Part::ProviderToolCall(part))
            if part.tool.namespace == "acme" && part.continuity.is_none()
    ));
    assert!(matches!(
        second.message.parts.get(6),
        Some(north_domain::Part::ProviderToolResult(part))
            if part.tool.namespace == "acme" && part.continuity.is_none()
    ));
    assert!(matches!(
        second.message.parts.get(7),
        Some(north_domain::Part::Refusal(part)) if part.text == "cannot"
    ));
    assert!(matches!(
        second.message.parts.get(8),
        Some(north_domain::Part::Extension(part))
            if part.namespace == "acme.custom"
    ));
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

#[tokio::test]
async fn standard_conversation_operations_over_the_real_carrier() -> Check {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let listen: SocketAddr = listener.local_addr()?;
    drop(listener);
    let endpoint = Endpoint::new(&format!("http://{listen}"), TOKEN)?;
    let settings = RuntimeSettings {
        listen,
        bearer: TOKEN.into(),
        owner: Owner::new(PrincipalId::new("owner")?, ScopeId::new("local")?),
        parallelism: NonZeroUsize::MIN,
        recovery_bound: NonZeroUsize::MIN,
    };
    let (store, seeded) = seeded_store()?;
    let operations = registry(Arc::clone(&store))?;
    let model = ModelRef::new(ProviderId::new("fixture")?, ModelId::new("idle")?);
    let stop = CancellationToken::new();
    let (ready, start) = tokio::sync::oneshot::channel();
    let server = run(
        settings,
        north_store_memory::Memory::new(),
        Idle(model, GenerationCapabilities::default()),
        [0; 32],
        north_agents::empty_registry(),
        stop.clone().cancelled_owned(),
        move |_| {
            ready
                .send(())
                .map_err(|()| "client readiness receiver closed")?;
            Ok((operations, permits))
        },
    );
    let client = async {
        let result = tokio::time::timeout(Duration::from_secs(10), async {
            start.await?;
            exercise(endpoint.clone(), seeded, store).await
        })
        .await;
        stop.cancel();
        result
    };
    let joined = Box::pin(async { tokio::join!(server, client) });
    let (server, client) = tokio::time::timeout(Duration::from_secs(20), joined).await?;
    server?;
    client??;
    Ok(())
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "one sequential protocol walk covers all writer-release failure paths and primary error preservation"
)]
async fn writer_release_failures_preserve_primary_results_and_never_leak() -> Check {
    let (fake, faults) = FakeStore::with_faults();
    let store: Arc<dyn ConversationStore<Writer = ConversationWriter>> =
        Arc::new(StoreAdapter::new(fake));
    let conversation = seed(store.as_ref())?;
    let operations = registry(Arc::clone(&store))?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let listen: SocketAddr = listener.local_addr()?;
    drop(listener);
    let endpoint = Endpoint::new(&format!("http://{listen}"), TOKEN)?;
    let settings = RuntimeSettings {
        listen,
        bearer: TOKEN.into(),
        owner: Owner::new(PrincipalId::new("owner")?, ScopeId::new("local")?),
        parallelism: NonZeroUsize::MIN,
        recovery_bound: NonZeroUsize::MIN,
    };
    let model = ModelRef::new(ProviderId::new("fixture")?, ModelId::new("idle")?);
    let stop = CancellationToken::new();
    let (ready, start) = tokio::sync::oneshot::channel();
    let server = run(
        settings,
        north_store_memory::Memory::new(),
        Idle(model, GenerationCapabilities::default()),
        [0; 32],
        north_agents::empty_registry(),
        stop.clone().cancelled_owned(),
        move |_| {
            ready
                .send(())
                .map_err(|()| "client readiness receiver closed")?;
            Ok((operations, permits))
        },
    );
    let client = async {
        let result = tokio::time::timeout(Duration::from_secs(10), async {
            start.await?;
            let offer = Negotiate {
                client: north_domain::ClientId::generate(),
                domain: NorthDomain::identity()?,
                capabilities: vec![],
            };
            let mut client =
                Client::connect(endpoint.websocket::<NorthDomain>().await?, offer, 16).await?;
            let binding = attach_service(&mut client).await?;
            let delete = contract("north.conversations.delete")?;
            let revert = contract("north.conversations.revert")?;

            let before = faults.release_calls();
            faults.fail_release(1);
            let response = invoke_raw(
                &mut client,
                &binding,
                &delete,
                DeleteConversationInput {
                    conversation: conversation.to_string(),
                    expected_content_revision: 99,
                },
            )
            .await?;
            assert!(matches!(
                response,
                Response::Rejected(ref error)
                    if error.code == ErrorCode::Standard(StandardErrorCode::Conflict)
            ));
            assert_eq!(faults.release_calls(), before.saturating_add(1));

            let before = faults.release_calls();
            faults.fail_get(1);
            faults.fail_release(1);
            let response = invoke_raw(
                &mut client,
                &binding,
                &delete,
                DeleteConversationInput {
                    conversation: conversation.to_string(),
                    expected_content_revision: 0,
                },
            )
            .await?;
            assert!(matches!(
                response,
                Response::Rejected(ref error)
                    if error.code == ErrorCode::Standard(StandardErrorCode::BackendFailure)
            ));
            assert_eq!(faults.release_calls(), before.saturating_add(1));

            let before = faults.release_calls();
            faults.hide_get(1);
            let response = invoke_raw(
                &mut client,
                &binding,
                &delete,
                DeleteConversationInput {
                    conversation: conversation.to_string(),
                    expected_content_revision: 0,
                },
            )
            .await?;
            assert!(matches!(
                response,
                Response::Rejected(ref error)
                    if error.code == ErrorCode::Standard(StandardErrorCode::NotFound)
            ));
            assert_eq!(faults.release_calls(), before.saturating_add(1));

            let read: ReadConversationOutput = invoke(
                &mut client,
                &binding,
                &contract("north.conversations.read")?,
                ReadConversationInput {
                    conversation: conversation.to_string(),
                    snapshot: None,
                    after: None,
                    limit: None,
                },
            )
            .await?;
            let first = read.entries.first().ok_or("missing first entry")?;
            let before = faults.release_calls();
            faults.fail_release(1);
            let reverted: RevertConversationOutput = invoke(
                &mut client,
                &binding,
                &revert,
                RevertConversationInput {
                    conversation: conversation.to_string(),
                    expected_content_revision: read.snapshot.content_revision,
                    segment: first.segment.clone(),
                    item: first.item.clone(),
                    boundary: MessageBoundaryWire::Before,
                },
            )
            .await?;
            assert_eq!(reverted.receipt.conversation, conversation.to_string());
            assert_eq!(faults.release_calls(), before.saturating_add(1));

            let before = faults.release_calls();
            faults.fail_release(1);
            let response = invoke_raw(
                &mut client,
                &binding,
                &revert,
                RevertConversationInput {
                    conversation: conversation.to_string(),
                    expected_content_revision: read.snapshot.content_revision,
                    segment: first.segment.clone(),
                    item: first.item.clone(),
                    boundary: MessageBoundaryWire::Before,
                },
            )
            .await?;
            assert!(matches!(
                response,
                Response::Rejected(ref error)
                    if error.code == ErrorCode::Standard(StandardErrorCode::Conflict)
            ));
            assert_eq!(faults.release_calls(), before.saturating_add(1));
            client.shutdown().await?;
            Ok::<(), Box<dyn std::error::Error>>(())
        })
        .await;
        stop.cancel();
        result
    };
    let joined = Box::pin(async { tokio::join!(server, client) });
    let (server, client) = tokio::time::timeout(Duration::from_secs(20), joined).await?;
    server?;
    client??;
    Ok(())
}
