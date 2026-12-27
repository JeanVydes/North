//! Production retained delivery across real RAEP 3.0 network connections.
#![cfg(target_os = "linux")]
#[path = "../src/service/operations/admission.rs"]
mod admission;
#[path = "../src/retention.rs"]
mod retention;

use norte_core::{
    ContinuityAdapter, GenerationCapabilities, Model, ModelId, ModelRef, ModelRequest, ModelStream,
    ProviderId, no_continuity::NoContinuity,
};
use north_daemon::{RuntimeSettings, run};
use north_domain::{
    AttachAccess, AttachRequest, Attachment, ClientId, ContractVersion, DiscoverRequest, Domain,
    Envelope, ErrorCode, ExtensionName, Frame, FrameId, InvocationId, InvocationOutcome,
    InvokeRequest, Negotiate, NorthDomain, NorthSessionTarget, OperationContractId, Request,
    ResourceRef, Response, Scope, SessionTarget, StandardErrorCode, StandardScope,
};
use north_operation_api::ScopeCheck;
use north_operation_api::{Behavior, OperationRegistrar, OperationRegistry, RetentionSpec};
use north_runtime::{Owner, PrincipalId, ScopeId};
use raep_client::Client;
use raep_net::{Endpoint, NetworkCarrier};

use std::{
    num::{NonZeroU64, NonZeroUsize},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{net::TcpListener, sync::Notify};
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

async fn attach(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
) -> Check<Attachment> {
    let request = AttachRequest {
        target: SessionTarget::Create(NorthSessionTarget::Service),
        access: AttachAccess::AcquireController,
        invocation: InvocationId::generate(),
        after: None,
    };
    match exchange(client, Request::Attach(request)).await? {
        Response::Attached(binding) => Ok(binding),
        _ => Err("expected session".into()),
    }
}

#[path = "retained_delivery/work.rs"]
mod work;
use work::Work;

fn request(
    binding: &Attachment,
    id: &OperationContractId,
    invocation: &InvocationId,
) -> Check<Request> {
    #[derive(serde::Serialize)]
    struct Call<'a> {
        attachment: &'a north_domain::AttachmentId,
        invocation: &'a InvocationId,
        contract: &'a OperationContractId,
        resource: ResourceRef,
        input: &'a str,
    }
    let bytes = serde_json::to_vec(&Call {
        attachment: &binding.attachment,
        invocation,
        contract: id,
        resource: ResourceRef::Session(binding.session.clone()),
        input: "original",
    })?;
    Ok(Request::Invoke(serde_json::from_slice::<InvokeRequest>(
        &bytes,
    )?))
}

async fn exercise(
    endpoint: Endpoint,
    allowed: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
    started: Arc<Notify>,
    release: Arc<Notify>,
) -> Check {
    let offer = || -> Check<Negotiate> {
        Ok(Negotiate {
            client: ClientId::generate(),
            domain: NorthDomain::identity()?,
            capabilities: vec![],
        })
    };
    let mut first =
        Client::connect(endpoint.websocket::<NorthDomain>().await?, offer()?, 16).await?;
    let Response::Discovery(catalog) =
        exchange(&mut first, Request::Discover(DiscoverRequest {})).await?
    else {
        return Err("missing discovery".into());
    };
    let [operation] = catalog.operations.as_slice() else {
        return Err("missing operation".into());
    };
    let binding = attach(&mut first).await?;
    let invocation = InvocationId::generate();
    first
        .send(Envelope::new(
            FrameId::generate(),
            0,
            (),
            request(&binding, &operation.id, &invocation)?,
        ))
        .await?;
    started.notified().await;
    first.shutdown().await?;
    release.notify_one();
    let mut second =
        Client::connect(endpoint.websocket::<NorthDomain>().await?, offer()?, 16).await?;
    let attach_request = AttachRequest {
        target: SessionTarget::Existing(binding.session.clone()),
        access: AttachAccess::Observe,
        invocation: InvocationId::generate(),
        after: None,
    };
    let Response::Attached(reconnected) =
        exchange(&mut second, Request::Attach(attach_request)).await?
    else {
        return Err("reconnection denied".into());
    };
    for _ in 0..2 {
        assert!(
            matches!(exchange(&mut second, request(&reconnected, &operation.id, &invocation)?).await?,
            Response::Invoked(InvocationOutcome::Returned(value)) if value == "original")
        );
    }
    allowed.store(false, Ordering::SeqCst);
    assert!(
        matches!(exchange(&mut second, request(&reconnected, &operation.id, &invocation)?).await?,
        Response::Rejected(error) if error.code == ErrorCode::Standard(StandardErrorCode::Forbidden))
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    second.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn retained_result_survives_connection_loss_with_fresh_authority() -> Check {
    run_retained_test(north_operation_api::SideEffect::ReadOnly, exercise).await
}

async fn expect_rejected(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    expected_request: &FrameId,
) -> Check<north_domain::ProtocolError> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let msg = client
                .receive()
                .await?
                .ok_or("connection closed before correlated rejection")?;
            if let Frame::Response(response) = msg.frame {
                assert_eq!(response.header.metadata.request, *expected_request);
                return match response.message {
                    Response::Rejected(error) => Ok(error),
                    other => Err(format!("expected rejection, got {other:?}").into()),
                };
            }
        }
    })
    .await?
}

async fn exercise_displaced_controller(
    endpoint: Endpoint,
    _allowed: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
    started: Arc<Notify>,
    release: Arc<Notify>,
) -> Check {
    let offer = || -> Check<Negotiate> {
        Ok(Negotiate {
            client: ClientId::generate(),
            domain: NorthDomain::identity()?,
            capabilities: vec![],
        })
    };
    let mut first =
        Client::connect(endpoint.websocket::<NorthDomain>().await?, offer()?, 16).await?;
    let Response::Discovery(catalog) =
        exchange(&mut first, Request::Discover(DiscoverRequest {})).await?
    else {
        return Err("missing discovery".into());
    };
    let [operation] = catalog.operations.as_slice() else {
        return Err("missing operation".into());
    };
    let binding = attach(&mut first).await?;
    let invocation = InvocationId::generate();
    let req_frame_id = first
        .send(Envelope::new(
            FrameId::generate(),
            0,
            (),
            request(&binding, &operation.id, &invocation)?,
        ))
        .await?;
    started.notified().await;

    // Controller B atomically displaces Controller A while the retained work is in flight.
    let mut second =
        Client::connect(endpoint.websocket::<NorthDomain>().await?, offer()?, 16).await?;
    let replace = AttachRequest {
        target: SessionTarget::Existing(binding.session.clone()),
        access: AttachAccess::ReplaceController {
            expected: binding.attachment.clone(),
        },
        invocation: InvocationId::generate(),
        after: None,
    };
    let Response::Attached(replacement) = exchange(&mut second, Request::Attach(replace)).await?
    else {
        return Err("controller replacement denied".into());
    };

    release.notify_one();

    // Displaced Controller A must receive a correlated rejection, never the retained payload.
    let in_flight_error = expect_rejected(&mut first, &req_frame_id).await?;
    assert_eq!(
        in_flight_error.code,
        ErrorCode::Standard(StandardErrorCode::Forbidden),
        "unexpected rejection code for in-flight call: {in_flight_error:?}"
    );

    // Displaced Controller A cannot subsequently read the retained result either.
    let retry_frame_id = first
        .send(Envelope::new(
            FrameId::generate(),
            0,
            (),
            request(&binding, &operation.id, &invocation)?,
        ))
        .await?;
    let retry_error = expect_rejected(&mut first, &retry_frame_id).await?;
    assert_eq!(
        retry_error.code,
        ErrorCode::Standard(StandardErrorCode::Forbidden),
        "unexpected rejection code for retained read: {retry_error:?}"
    );

    // Replacement Controller B reads the exact retained result without re-executing.
    let reply = exchange(
        &mut second,
        request(&replacement, &operation.id, &invocation)?,
    )
    .await?;
    assert!(
        matches!(reply, Response::Invoked(InvocationOutcome::Returned(ref value)) if value == "original"),
        "expected retained result for replacement controller, got {reply:?}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let _ = first.shutdown().await;
    second.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn displaced_controller_cannot_receive_or_read_retained_result() -> Check {
    run_retained_test(
        north_operation_api::SideEffect::Mutating,
        exercise_displaced_controller,
    )
    .await
}

async fn run_retained_test<F, Fut>(
    side_effect: north_operation_api::SideEffect,
    scenario: F,
) -> Check
where
    F: FnOnce(Endpoint, Arc<AtomicBool>, Arc<AtomicUsize>, Arc<Notify>, Arc<Notify>) -> Fut,
    Fut: std::future::Future<Output = Check>,
{
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let listen = listener.local_addr()?;
    drop(listener);
    let endpoint = Endpoint::new(&format!("http://{listen}"), TOKEN)?;
    let owner = Owner::new(PrincipalId::new("owner")?, ScopeId::new("local")?);
    let settings = RuntimeSettings {
        listen,
        bearer: TOKEN.into(),
        owner: owner.clone(),
        parallelism: NonZeroUsize::MIN,
        recovery_bound: NonZeroUsize::MIN,
    };
    let model = ModelRef::new(ProviderId::new("fixture")?, ModelId::new("idle")?);
    let stop = CancellationToken::new();
    let revoked = stop.clone();
    let allowed = Arc::new(AtomicBool::new(true));
    let grants = allowed.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let work = Work {
        id: OperationContractId {
            name: ExtensionName::new("fixture.retained")?,
            version: ContractVersion::new("1")?,
        },
        side_effect,
        calls: calls.clone(),
        started: started.clone(),
        release: release.clone(),
    };
    let (ready, start) = tokio::sync::oneshot::channel();
    let server = run(
        settings,
        retention::RetentionLimits::default().memory()?,
        Idle(model, GenerationCapabilities::default()),
        [0; 32],
        north_agents::empty_registry(),
        stop.clone().cancelled_owned(),
        move |supervisor| {
            let mut operations = OperationRegistry::new(1, 16_384, 16_384);
            let behavior = Behavior::new(Arc::new(admission::Admit {
                supervisor: supervisor.clone(),
                owner,
                revoked,
                retention: retention::RetentionLimits::default(),
            }));
            OperationRegistrar::new(&mut operations, behavior)
                .register_retained(
                    work,
                    RetentionSpec {
                        max_bytes: NonZeroUsize::new(1024).unwrap_or(NonZeroUsize::MIN),
                        ttl_millis: NonZeroU64::new(60_000).unwrap_or(NonZeroU64::MIN),
                    },
                )
                .map_err(|_| "registration failed")?;
            ready.send(()).map_err(|()| "readiness receiver closed")?;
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
        let result = tokio::time::timeout(Duration::from_secs(10), async {
            start.await?;
            scenario(endpoint, allowed, calls, started, release).await
        })
        .await;
        stop.cancel();
        result
    };
    let (server, client) = Box::pin(tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(server, client)
    }))
    .await?;
    server?;
    client??;
    Ok(())
}
