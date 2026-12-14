//! Static read-only fixtures. No extension is installed by the product.
use super::{Access, Host, Observations, OperationGate, OperationRegistry, serve_registered};
use norte_core::{
    ContinuityAdapter, GenerationCapabilities, Model, ModelId, ModelRef, ModelRequest, ModelStream,
    ProviderId, no_continuity::NoContinuity,
};
use north_runtime::{Owner, PrincipalId, ScopeId, supervisor::Supervisor};
use raep_client::Client;
use raep_net::{Endpoint, NetworkCarrier};
use raep_ports::{
    Authorization, Authorizer, BoxFuture, InvocationContext, OperationHandler, OperationSpec,
    RuntimeFuture, ScopeCheck,
};
use raep_types::{
    AttachAccess, AttachRequest, Attachment, CapabilitySet, ClientId, ContractVersion,
    DiscoverRequest, Envelope, ErrorCode, ExtensionName, Frame, FrameId, Idempotency, InvocationId,
    InvocationMode, InvocationOutcome, InvokeRequest, Negotiate, OperationContractId,
    OperationDescriptor, Principal, Request, ResourceKind, ResourceRef, Response, Scope,
    SessionTarget, SideEffect, StandardErrorCode, StandardScope,
};
use schemars::{JsonSchema, generate::SchemaSettings};
use std::{
    convert::Infallible,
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
impl<I: JsonSchema, O: JsonSchema> OperationSpec for Read<I, O> {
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
            // The pinned upstream descriptor requires both fields even for typed registration.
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
impl<I: JsonSchema + Send + 'static, O: JsonSchema + Send + 'static> OperationHandler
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

struct Grants(Access, Arc<AtomicBool>, Principal);
impl Authorizer for Grants {
    type Error = Infallible;
    fn authorize<'a>(
        &'a self,
        principal: &'a Principal,
        check: &'a ScopeCheck,
    ) -> BoxFuture<'a, Result<Authorization, Self::Error>> {
        let Some(contract) = &check.operation else {
            return self.0.authorize(principal, check);
        };
        let grant = match (&check.scope, &check.resource) {
            (Scope::Standard(StandardScope::Discover), ResourceRef::Server) => true,
            (Scope::Extension(scope), ResourceRef::Session(_)) => {
                scope == &contract.name && self.1.load(Ordering::SeqCst)
            }
            _ => false,
        };
        if principal == &self.2 && grant {
            return Box::pin(async { Ok(Authorization::Allowed) });
        }
        self.0.authorize(principal, check)
    }
}

async fn exchange(client: &mut Client<NetworkCarrier>, request: Request) -> Check<Response> {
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
    attachment: &'a raep_types::AttachmentId,
    invocation: InvocationId,
    contract: &'a OperationContractId,
    resource: ResourceRef,
    input: I,
}

async fn invoke<I: serde::Serialize>(
    client: &mut Client<NetworkCarrier>,
    binding: &Attachment,
    contract: &OperationContractId,
    input: I,
) -> Check<Response> {
    // Keep fixture data typed up to the upstream request codec.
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

async fn exercise(endpoint: Endpoint, allowed: Arc<AtomicBool>, calls: Arc<AtomicUsize>) -> Check {
    let mut client = Client::connect(
        endpoint.websocket().await?,
        Negotiate {
            client: ClientId::generate(),
            capabilities: vec![],
        },
        16,
    )
    .await?;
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
    let attach = AttachRequest {
        target: SessionTarget::Create(agent.id.clone()),
        access: AttachAccess::AcquireController,
        invocation: InvocationId::generate(),
        after: None,
    };
    let Response::Attached(binding) = exchange(&mut client, Request::Attach(attach)).await? else {
        return Err("expected session".into());
    };
    assert!(
        matches!(invoke(&mut client,&binding,&count.id,"abc").await?,Response::Invoked(InvocationOutcome::Returned(n)) if n == 3)
    );
    assert!(
        matches!(invoke(&mut client,&binding,&even.id,12_u16).await?,Response::Invoked(InvocationOutcome::Returned(flag)) if flag.as_bool() == Some(true))
    );
    assert!(
        matches!(invoke(&mut client,&binding,&label.id,false).await?,Response::Invoked(InvocationOutcome::Returned(text)) if text == "false")
    );
    assert!(matches!(
        invoke(&mut client, &binding, &count.id, true).await?,
        Response::Rejected(error) if error.code == ErrorCode::Standard(StandardErrorCode::MalformedRequest)
    ));
    allowed.store(false, Ordering::SeqCst);
    assert!(
        matches!(invoke(&mut client,&binding,&count.id,"abc").await?,Response::Rejected(error) if error.code==ErrorCode::Standard(StandardErrorCode::Forbidden))
    );
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    client.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn heterogeneous_reads_use_the_daemon_registry() -> Check {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = Endpoint::new(&format!("http://{}", listener.local_addr()?), TOKEN)?;
    let temp = tempfile::tempdir()?;
    let store = crate::SqliteStore::open(&temp.path().join("state"))?;
    let owner = Owner::new(PrincipalId::new("owner")?, ScopeId::new("local")?);
    let model = ModelRef::new(ProviderId::new("fixture")?, ModelId::new("idle")?);
    let stop = CancellationToken::new();
    let cap = NonZeroUsize::MIN;
    let (supervisor, worker) = Supervisor::start(
        store,
        Idle(model.clone(), GenerationCapabilities::default()),
        &owner,
        cap,
        cap,
        stop.clone(),
    )
    .await?;
    let gate = Arc::new(OperationGate::default());
    let observations = Observations::new(owner.clone(), supervisor.observations(), gate.clone());
    let host = Arc::new(Host::new(owner, supervisor, model, [0; 32], gate.clone())?);
    let access = Access::new(
        TOKEN.into(),
        host.agent.clone(),
        host.principal.clone(),
        gate.clone(),
    )?;
    let allowed = Arc::new(AtomicBool::new(true));
    let calls = Arc::new(AtomicUsize::new(0));
    let grants = Grants(access.clone(), allowed.clone(), host.principal.clone());
    let server = tokio::spawn(serve_registered(
        listener,
        access,
        grants,
        host,
        observations,
        registry(&calls)?,
        stop.clone().cancelled_owned(),
    ));
    let result =
        tokio::time::timeout(Duration::from_secs(10), exercise(endpoint, allowed, calls)).await;
    let drain = gate.close();
    stop.cancel();
    server.await??;
    worker.await??;
    drain.wait().await;
    result?
}
