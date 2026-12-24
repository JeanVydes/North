//! Standard remote conversation operations over the real daemon/client
//! carrier, served by an in-memory test backend through the standard
//! adapter. The wire contract is the North standard; the backend is an
//! interchangeable test fixture, never part of the contract.

#![cfg(target_os = "linux")]

mod common;

use common::FakeStore;
use norte_core::{
    ContinuityAdapter, GenerationCapabilities, Model, ModelId, ModelRef, ModelRequest, ModelStream,
    ProviderId, no_continuity::NoContinuity,
};
use north_conversations::{
    ConversationId, ConversationName, ConversationOperationSource, ConversationStore,
    ConversationWriter, CreateConversation, ItemId, MessageProvenance, NewMessage, OperationId,
    Wait, service::adapter::StoreAdapter,
};
use north_daemon::{RuntimeSettings, run};
use north_domain::Domain;
use north_domain::{
    AttachAccess, AttachRequest, Attachment, DiscoverRequest, Envelope, Frame, FrameId,
    InvocationId, InvocationOutcome, InvokeRequest, Negotiate, NorthDomain, NorthSessionTarget,
    OperationContractId, OperationDescriptor, Request, ResourceRef, Response, SessionTarget,
};
use north_operation_api::{
    Admission, Behavior, InvocationView, OperationRegistrar, OperationRegistry, RuntimeError,
    Scope, ScopeCheck, StandardScope,
};
use north_runtime::{Owner, PrincipalId, ScopeId};
use raep_client::Client;
use raep_net::{Endpoint, NetworkCarrier};
use raep_ports::BoxFuture;
use std::{any::Any, net::SocketAddr, num::NonZeroUsize, sync::Arc, time::Duration};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;
const TOKEN: &str = "loopback-test-conversation-operations-0001";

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
    let mut registry = OperationRegistry::new(3, 16_384, 16_384);
    let registrar =
        OperationRegistrar::new(&mut registry, Behavior::new(Arc::new(DirectAdmission)));
    let mut registrar = registrar;
    for source in [
        ConversationOperationSource::create_source(Arc::clone(&store))?,
        ConversationOperationSource::list_source(Arc::clone(&store))?,
        ConversationOperationSource::read_source(store)?,
    ] {
        source.register(&mut registrar)?;
    }
    if registrar.failed() {
        return Err("conversation operation registration failed".into());
    }
    Ok(registry)
}

fn permits(check: &ScopeCheck) -> bool {
    match (&check.scope, &check.resource) {
        (Scope::Standard(StandardScope::Discover), ResourceRef::Server) => true,
        (Scope::Extension(name), ResourceRef::Session(_)) => [
            "north.conversations.create",
            "north.conversations.list",
            "north.conversations.read",
        ]
        .contains(&name.as_str()),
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

#[derive(serde::Serialize)]
struct Call<'a, I> {
    attachment: &'a north_domain::AttachmentId,
    invocation: InvocationId,
    contract: &'a OperationContractId,
    resource: ResourceRef,
    input: I,
}

#[derive(serde::Serialize)]
struct CreateInput<'a> {
    name: &'a str,
}

#[derive(serde::Serialize)]
struct ReadInput<'a> {
    conversation: &'a str,
}

#[derive(serde::Serialize)]
struct EmptyInput {}

async fn invoke<I: serde::Serialize>(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    binding: &Attachment,
    contract: &OperationContractId,
    input: I,
) -> Check<Response> {
    let wire = serde_json::to_vec(&Call {
        attachment: &binding.attachment,
        invocation: InvocationId::generate(),
        contract,
        resource: ResourceRef::Session(binding.session.clone()),
        input,
    })?;
    let request: InvokeRequest = serde_json::from_slice(&wire)?;
    exchange(client, Request::Invoke(request)).await
}

fn unexpected() -> Box<dyn std::error::Error> {
    "expected returned invocation".into()
}

fn seeded_store() -> Check<(
    Arc<dyn ConversationStore<Writer = ConversationWriter>>,
    ConversationId,
)> {
    let store = Arc::new(StoreAdapter::new(FakeStore::new()));
    let service: Arc<dyn ConversationStore<Writer = ConversationWriter>> = store.clone();
    let id = ConversationId::generate();
    service.create(
        CreateConversation {
            id,
            operation_id: OperationId::generate(),
            name: ConversationName::new("seeded")?,
            messages: vec![NewMessage {
                id: ItemId::generate(),
                message: norte_core::Message::user("hello"),
                provenance: MessageProvenance::User,
                evidence: north_conversations::MessageEvidence::default(),
            }],
        },
        &Wait::new(Duration::from_secs(5)),
    )?;
    Ok((service, id))
}

async fn attach_agent(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
) -> Check<Attachment> {
    let Response::Attached(binding) = exchange(
        client,
        Request::Attach(AttachRequest {
            target: SessionTarget::Create(NorthSessionTarget::Agent(north_domain::AgentId::new(
                "north",
            )?)),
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

async fn exercise(endpoint: Endpoint, seeded: ConversationId) -> Check {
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
    for expected in [
        "north.conversations.create",
        "north.conversations.list",
        "north.conversations.read",
    ] {
        assert!(names.contains(&expected), "{names:?} missing {expected}");
    }
    let binding = attach_agent(&mut client).await?;

    let Response::Invoked(InvocationOutcome::Returned(created)) = invoke(
        &mut client,
        &binding,
        &contract("north.conversations.create")?,
        CreateInput { name: "demo" },
    )
    .await?
    else {
        return Err(unexpected());
    };
    let created_id = created
        .get("conversation")
        .and_then(|value| value.as_str())
        .ok_or("missing created conversation")?
        .to_owned();
    assert_eq!(
        created.get("name").and_then(|value| value.as_str()),
        Some("demo")
    );

    // An exact retry of the same invocation identity is not expressible
    // through fresh client invocation ids; a second create is a second
    // conversation whose listing must contain both, in identity order.
    let Response::Invoked(InvocationOutcome::Returned(listed)) = invoke(
        &mut client,
        &binding,
        &contract("north.conversations.list")?,
        EmptyInput {},
    )
    .await?
    else {
        return Err(unexpected());
    };
    let conversations = listed
        .get("conversations")
        .and_then(|value| value.as_array())
        .ok_or("missing conversations")?;
    assert_eq!(conversations.len(), 2, "{listed}");
    assert!(conversations.iter().any(|entry| {
        entry.get("conversation").and_then(|value| value.as_str()) == Some(created_id.as_str())
    }));

    let Response::Invoked(InvocationOutcome::Returned(read)) = invoke(
        &mut client,
        &binding,
        &contract("north.conversations.read")?,
        ReadInput {
            conversation: &seeded.to_string(),
        },
    )
    .await?
    else {
        return Err(unexpected());
    };
    let entries = read
        .get("entries")
        .and_then(|value| value.as_array())
        .ok_or("missing entries")?;
    assert_eq!(entries.len(), 1, "{read}");
    let first = entries.first().ok_or("missing first entry")?;
    assert_eq!(
        first.get("text").and_then(|value| value.as_str()),
        Some("hello")
    );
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
    let operations = registry(store)?;
    let model = ModelRef::new(ProviderId::new("fixture")?, ModelId::new("idle")?);
    let stop = CancellationToken::new();
    let (ready, start) = tokio::sync::oneshot::channel();
    let server = run(
        settings,
        north_store_memory::Memory::new(),
        Idle(model, GenerationCapabilities::default()),
        [0; 32],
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
            exercise(endpoint.clone(), seeded).await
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
