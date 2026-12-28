//! B3-01 end-to-end fencing matrix over loopback RAEP WebSocket.
#![cfg(target_os = "linux")]

#[path = "operations/idle.rs"]
mod idle;

use std::{
    error::Error,
    num::NonZeroUsize,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use norte_core::{GenerationCapabilities, ModelId, ModelRef, ProviderId};
use north_daemon::{RuntimeSettings, run};
use north_domain::{
    AttachAccess, AttachRequest, CapabilitySet, ClientId, ContractVersion, Domain, Envelope,
    ErrorCode, ExtensionName, Frame, FrameId, Idempotency, InvocationId, InvocationMode,
    InvocationOutcome, InvokeRequest, Message, Negotiate, NorthDomain, NorthSessionTarget,
    OperationContractId, OperationDescriptor, Request, ResourceKind, ResourceRef, Response, Scope,
    SessionTarget, SideEffect, StandardErrorCode, StandardScope, SubmitRequest,
};
use north_operation_api::{InvocationContext, OperationRegistry, ScopeCheck};
use north_runtime::{Owner, PrincipalId, ScopeId};
use north_store_memory::Memory;
use raep_client::Client;
use raep_net::{Endpoint, NetworkCarrier};
use raep_ports::{OperationHandler, OperationSpec, RuntimeFuture};
use schemars::generate::SchemaSettings;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn Error>>;
const TOKEN: &str = "north-fencing-matrix-fixture-token-0001";

struct FencedOp {
    id: OperationContractId,
    calls: Arc<AtomicUsize>,
}

impl OperationSpec<NorthDomain> for FencedOp {
    type Input = u32;
    type Output = u32;
    fn descriptor(&self) -> OperationDescriptor {
        OperationDescriptor {
            id: self.id.clone(),
            scope: Scope::Extension(self.id.name.clone()),
            title: "Fenced Fixture".into(),
            description: None,
            input_schema: SchemaSettings::draft2020_12()
                .into_generator()
                .into_root_schema_for::<u32>()
                .into(),
            output_schema: SchemaSettings::draft2020_12()
                .for_serialize()
                .into_generator()
                .into_root_schema_for::<u32>()
                .into(),
            resources: vec![ResourceKind::Session],
            requires: CapabilitySet::new(),
            side_effect: SideEffect::Mutating,
            mode: InvocationMode::Immediate,
            idempotency: Idempotency::RequestId,
        }
    }
}

impl OperationHandler<NorthDomain> for FencedOp {
    fn invoke<'a>(
        &'a self,
        _: &'a InvocationContext,
        _: &'a ResourceRef,
        input: u32,
    ) -> RuntimeFuture<'a, InvocationOutcome<u32>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move { Ok(InvocationOutcome::Returned(input)) })
    }
}

async fn connect(
    addr: std::net::SocketAddr,
) -> Check<Client<NorthDomain, NetworkCarrier<NorthDomain>>> {
    let ep = Endpoint::new(&format!("http://{addr}"), TOKEN)?;
    let offer = Negotiate {
        client: ClientId::generate(),
        domain: NorthDomain::identity()?,
        capabilities: vec![],
    };
    Ok(Client::connect(ep.websocket::<NorthDomain>().await?, offer, 16).await?)
}

async fn exchange(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    req: Request,
) -> Check<Response> {
    let id = client
        .send(Envelope::new(FrameId::generate(), 0, (), req))
        .await?;
    loop {
        let Frame::Response(resp) = client.receive().await?.ok_or("eof")?.frame else {
            continue;
        };
        assert_eq!(resp.header.metadata.request, id);
        return Ok(resp.message);
    }
}

#[derive(serde::Serialize)]
struct Call<'a> {
    attachment: &'a north_domain::AttachmentId,
    invocation: InvocationId,
    contract: &'a OperationContractId,
    resource: ResourceRef,
    input: u32,
}

async fn invoke_u32(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    attachment: &north_domain::AttachmentId,
    contract: &OperationContractId,
    session: &north_domain::SessionId,
    input: u32,
) -> Check<Response> {
    let wire = serde_json::to_vec(&Call {
        attachment,
        invocation: InvocationId::generate(),
        contract,
        resource: ResourceRef::Session(session.clone()),
        input,
    })?;
    let request: InvokeRequest = serde_json::from_slice(&wire)?;
    exchange(client, Request::Invoke(request)).await
}

async fn exercise_fencing(
    addr: std::net::SocketAddr,
    contract: &OperationContractId,
    allow: &AtomicBool,
    calls: &AtomicUsize,
) -> Check {
    let mut c1 = connect(addr).await?;
    let mut c2 = connect(addr).await?;
    let Response::Attached(b1) = exchange(
        &mut c1,
        Request::Attach(AttachRequest {
            target: SessionTarget::Create(NorthSessionTarget::Service),
            access: AttachAccess::AcquireController,
            invocation: InvocationId::generate(),
            after: None,
        }),
    )
    .await?
    else {
        return Err("expected c1 attached".into());
    };
    let Response::Attached(b2) = exchange(
        &mut c2,
        Request::Attach(AttachRequest {
            target: SessionTarget::Existing(b1.session.clone()),
            access: AttachAccess::ReplaceController {
                expected: b1.attachment.clone(),
            },
            invocation: InvocationId::generate(),
            after: None,
        }),
    )
    .await?
    else {
        return Err("expected c2 replacement".into());
    };
    assert_eq!(b2.session, b1.session);

    // Stale controller c1 cannot submit or invoke.
    let denied = exchange(
        &mut c1,
        Request::Submit(SubmitRequest {
            attachment: b1.attachment.clone(),
            invocation: InvocationId::generate(),
            message: Message::user("stale"),
        }),
    )
    .await?;
    assert!(matches!(denied, Response::Rejected(_)), "got {denied:?}");
    let denied_invoke = invoke_u32(&mut c1, &b1.attachment, contract, &b1.session, 7).await?;
    assert!(
        matches!(denied_invoke, Response::Rejected(_)),
        "got {denied_invoke:?}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // Active controller c2 can invoke while the operation grant is active.
    let ok = invoke_u32(&mut c2, &b2.attachment, contract, &b2.session, 7).await?;
    assert!(
        matches!(ok, Response::Invoked(InvocationOutcome::Returned(ref v)) if v == 7),
        "got {ok:?}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // Revoke operation grant before c2 invokes again: Forbidden before dispatch.
    allow.store(false, Ordering::SeqCst);
    let revoked = invoke_u32(&mut c2, &b2.attachment, contract, &b2.session, 8).await?;
    let Response::Rejected(err) = revoked else {
        return Err(format!("expected forbidden rejection, got {revoked:?}").into());
    };
    assert_eq!(err.code, ErrorCode::Standard(StandardErrorCode::Forbidden));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    c1.shutdown().await?;
    c2.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn displaced_controller_and_revoked_grant_block_submit_before_dispatch() -> Check {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    drop(listener);
    let allow = Arc::new(AtomicBool::new(true));
    let allow_gate = allow.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let contract = OperationContractId {
        name: ExtensionName::new("fixture.fenced_op")?,
        version: ContractVersion::new("1")?,
    };
    let mut ops = OperationRegistry::new(2, 16_384, 16_384);
    ops.register(FencedOp {
        id: contract.clone(),
        calls: calls.clone(),
    })?;
    let stop = CancellationToken::new();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let settings = RuntimeSettings {
        listen: addr,
        bearer: TOKEN.into(),
        owner: Owner::new(PrincipalId::new("fence")?, ScopeId::new("b3")?),
        parallelism: NonZeroUsize::new(2).unwrap_or(NonZeroUsize::MIN),
        recovery_bound: NonZeroUsize::new(8).unwrap_or(NonZeroUsize::MIN),
    };
    let model = idle::Idle(
        ModelRef::new(ProviderId::new("test")?, ModelId::new("idle")?),
        GenerationCapabilities::default(),
    );
    let server = run(
        settings,
        Memory::new(),
        model,
        [0; 32],
        north_agents::empty_registry(),
        stop.clone().cancelled_owned(),
        move |_| {
            let _ = ready_tx.send(());
            Ok((ops, move |c: &ScopeCheck| {
                allow_gate.load(Ordering::SeqCst)
                    || matches!(c.scope, Scope::Standard(StandardScope::Discover))
            }))
        },
    );
    let run_client = async {
        let result = tokio::time::timeout(Duration::from_secs(10), async {
            ready_rx.await?;
            exercise_fencing(addr, &contract, &allow, &calls).await
        })
        .await;
        stop.cancel();
        result
    };
    let joined = Box::pin(async { tokio::join!(server, run_client) });
    let (s, c) = tokio::time::timeout(Duration::from_secs(15), joined).await?;
    s?;
    c??;
    Ok(())
}
