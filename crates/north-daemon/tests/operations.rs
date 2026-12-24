//! Static read-only fixtures. No extension is installed by the product.
#![cfg(target_os = "linux")]

use norte_core::{
    ContinuityAdapter, GenerationCapabilities, Model, ModelId, ModelRef, ModelRequest, ModelStream,
    ProviderId, no_continuity::NoContinuity,
};
use north_daemon::{RuntimeSettings, run};
use north_domain::Domain;
use north_domain::{
    AttachAccess, AttachRequest, Attachment, CapabilitySet, ClientId, ContractVersion,
    DiscoverRequest, Envelope, ErrorCode, ExtensionName, Frame, FrameId, Idempotency, InvocationId,
    InvocationMode, InvocationOutcome, InvokeRequest, Negotiate, NorthDomain, NorthSessionTarget,
    OperationContractId, OperationDescriptor, Request, ResourceKind, ResourceRef, Response, Scope,
    SessionId, SessionTarget, SideEffect, StandardErrorCode, StandardScope,
};
use north_operation_api::{InvocationContext, OperationRegistry, ScopeCheck};
use north_runtime::{Owner, PrincipalId, ScopeId};
use raep_client::Client;
use raep_net::{Endpoint, NetworkCarrier};
use raep_ports::{OperationHandler, OperationSpec, RuntimeFuture};
use schemars::{JsonSchema, generate::SchemaSettings};
use std::{
    num::NonZeroUsize,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;
const TOKEN: &str = "loopback-test-operation-discovery-only";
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

struct Read<I, O> {
    name: ExtensionName,
    version: ContractVersion,
    calls: Arc<AtomicUsize>,
    evaluate: fn(I) -> O,
}
impl<I: JsonSchema, O: JsonSchema> OperationSpec<NorthDomain> for Read<I, O> {
    type Input = I;
    type Output = O;
    fn descriptor(&self) -> OperationDescriptor {
        OperationDescriptor {
            id: OperationContractId {
                name: self.name.clone(),
                version: self.version.clone(),
            },
            title: "Fixture".into(),
            scope: Scope::Extension(self.name.clone()),
            description: None,
            input_schema: SchemaSettings::draft2020_12()
                .into_generator()
                .into_root_schema_for::<I>()
                .into(),
            output_schema: SchemaSettings::draft2020_12()
                .for_serialize()
                .into_generator()
                .into_root_schema_for::<O>()
                .into(),
            resources: vec![ResourceKind::Session],
            requires: CapabilitySet::new(),
            side_effect: SideEffect::ReadOnly,
            mode: InvocationMode::Immediate,
            idempotency: Idempotency::Natural,
        }
    }
}
impl<I: JsonSchema + Send + 'static, O: JsonSchema + Send + 'static> OperationHandler<NorthDomain>
    for Read<I, O>
{
    fn invoke<'a>(
        &'a self,
        _: &'a InvocationContext,
        _: &'a ResourceRef,
        input: I,
    ) -> RuntimeFuture<'a, InvocationOutcome<O>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move { Ok(InvocationOutcome::Returned((self.evaluate)(input))) })
    }
}
fn registry(calls: &Arc<AtomicUsize>) -> Check<OperationRegistry> {
    let mut ops = OperationRegistry::new(3, 16_384, 16_384);
    let version = ContractVersion::new("1")?;
    ops.register(Read {
        name: ExtensionName::new("fixture.count")?,
        version: version.clone(),
        calls: calls.clone(),
        evaluate: |s: String| s.len(),
    })?;
    ops.register(Read {
        name: ExtensionName::new("fixture.even")?,
        version: version.clone(),
        calls: calls.clone(),
        evaluate: |n: u16| n.is_multiple_of(2),
    })?;
    ops.register(Read {
        name: ExtensionName::new("fixture.label")?,
        version,
        calls: calls.clone(),
        evaluate: |flag: bool| flag.to_string(),
    })?;
    Ok(ops)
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

async fn invoke<I: serde::Serialize>(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    binding: &Attachment,
    contract: &OperationContractId,
    session: &SessionId,
    input: I,
) -> Check<Response> {
    let wire = serde_json::to_vec(&Call {
        attachment: &binding.attachment,
        invocation: InvocationId::generate(),
        contract,
        resource: ResourceRef::Session(session.clone()),
        input,
    })?;
    let request: InvokeRequest = serde_json::from_slice(&wire)?;
    exchange(client, Request::Invoke(request)).await
}

async fn exercise(endpoint: Endpoint, allowed: Arc<AtomicBool>, calls: Arc<AtomicUsize>) -> Check {
    let domain = NorthDomain::identity()?;
    let offer = || Negotiate {
        client: ClientId::generate(),
        domain: domain.clone(),
        capabilities: vec![],
    };
    let mut client =
        Client::connect(endpoint.websocket::<NorthDomain>().await?, offer(), 16).await?;
    let Response::Discovery(catalog) =
        exchange(&mut client, Request::Discover(DiscoverRequest {})).await?
    else {
        return Err("missing discovery".into());
    };
    let [agent] = catalog.agents.as_slice() else {
        return Err("expected one agent".into());
    };
    let [count, even, label] = catalog.operations.as_slice() else {
        return Err("expected three contracts".into());
    };
    let binding = attach(&mut client, agent.agent.id.clone()).await?;
    let mut peer = Client::connect(endpoint.websocket::<NorthDomain>().await?, offer(), 16).await?;
    let other = attach(&mut peer, agent.agent.id.clone()).await?;
    assert_ne!(binding.session, other.session);
    successful_calls(&mut client, &binding, count, even, label).await?;
    assert!(matches!(
        invoke(&mut client, &binding, &count.id, &other.session, "abc").await?,
        Response::Rejected(error) if error.code == ErrorCode::Standard(StandardErrorCode::NotFound)
    ));
    peer.shutdown().await?;
    allowed.store(false, Ordering::SeqCst);
    assert!(matches!(
        exchange(&mut client, Request::Discover(DiscoverRequest {})).await?,
        Response::Discovery(catalog) if catalog.operations.is_empty() && catalog.agents.len() == 1
    ));
    assert!(matches!(
        invoke(&mut client, &binding, &count.id, &binding.session, "abc").await?,
        Response::Rejected(error) if error.code == ErrorCode::Standard(StandardErrorCode::Forbidden)
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    client.shutdown().await?;
    Ok(())
}

async fn attach(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    agent: north_domain::AgentId,
) -> Check<Attachment> {
    let request = AttachRequest {
        target: SessionTarget::Create(NorthSessionTarget::Agent(agent)),
        access: AttachAccess::AcquireController,
        invocation: InvocationId::generate(),
        after: None,
    };
    match exchange(client, Request::Attach(request)).await? {
        Response::Attached(binding) => Ok(binding),
        _ => Err("expected session".into()),
    }
}

async fn successful_calls(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    binding: &Attachment,
    count: &OperationDescriptor,
    even: &OperationDescriptor,
    label: &OperationDescriptor,
) -> Check {
    assert!(
        matches!(invoke(client,binding,&count.id,&binding.session,"abc").await?,Response::Invoked(InvocationOutcome::Returned(n)) if n == 3)
    );
    assert!(
        matches!(invoke(client,binding,&even.id,&binding.session,12_u16).await?,Response::Invoked(InvocationOutcome::Returned(flag)) if flag.as_bool() == Some(true))
    );
    assert!(
        matches!(invoke(client,binding,&label.id,&binding.session,false).await?,Response::Invoked(InvocationOutcome::Returned(text)) if text == "false")
    );
    assert!(matches!(
        invoke(client, binding, &count.id, &binding.session, true).await?,
        Response::Rejected(error) if error.code == ErrorCode::Standard(StandardErrorCode::MalformedRequest)
    ));
    Ok(())
}

#[tokio::test]
async fn heterogeneous_reads_use_the_public_daemon_registry() -> Check {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let listen = listener.local_addr()?;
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
    let allowed = Arc::new(AtomicBool::new(true));
    let calls = Arc::new(AtomicUsize::new(0));
    let grants = allowed.clone();
    let operations = registry(&calls)?;
    let agents_dir = tempfile::tempdir()?;
    std::fs::create_dir_all(agents_dir.path().join("agents"))?;
    std::fs::write(
        agents_dir.path().join("agents/north.toml"),
        "id = \"north\"\nname = \"North\"\n[instructions]\ntext = \"fixture\"\n",
    )?;
    let agents = north_agents::load_registry(agents_dir.path())?;
    let (ready, start) = tokio::sync::oneshot::channel();
    let server = run(
        settings,
        north_store_memory::Memory::new(),
        Idle(model, GenerationCapabilities::default()),
        [0; 32],
        agents,
        stop.clone().cancelled_owned(),
        move |_| {
            ready
                .send(())
                .map_err(|()| "client readiness receiver closed")?;
            Ok((operations, move |check: &ScopeCheck| {
                grants.load(Ordering::SeqCst)
                    && matches!(
                        check.scope,
                        Scope::Standard(StandardScope::Discover) | Scope::Extension(_)
                    )
            }))
        },
    );
    let client = async {
        let result = tokio::time::timeout(Duration::from_secs(5), async {
            start.await?;
            exercise(endpoint.clone(), allowed, calls).await
        })
        .await;
        stop.cancel();
        result
    };
    let joined = Box::pin(async { tokio::join!(server, client) });
    let (server, client) = tokio::time::timeout(Duration::from_secs(15), joined).await?;
    server?;
    client??;
    assert!(endpoint.websocket::<NorthDomain>().await.is_err());
    Ok(())
}
