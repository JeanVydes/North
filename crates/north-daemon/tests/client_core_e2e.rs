//! Real loopback `north-daemon` E2E driving two distinct consumers over `north-client`.
#![cfg(target_os = "linux")]

use async_trait::async_trait;
use futures_util::stream;
use norte_core::{
    ContinuityAdapter, GenerationCapabilities, Model, ModelId, ModelRef, ModelRequest, ModelStream,
    ProviderId, no_continuity::NoContinuity,
};
use north_client::{
    ClientConfig, ClientCoreError, DeliveryItem, ExecutionPhase, ExecutionTracker,
    MessageAssembler, NorthClient, SubmissionRequest, SystemClock, TrackerLimits, TypedInvocation,
    transports::native::{NativeTransport, NetworkError},
};
use north_daemon::{RuntimeSettings, run};
use north_domain::{
    AttachAccess, CapabilitySet, ContractVersion, Event, ExtensionName, FinishReason, Idempotency,
    InvocationMode, InvocationOutcome, Message, NorthMessageEvent, NorthSessionTarget,
    OperationContractId, OperationDescriptor, Part, ResourceKind, ResourceRef, Scope, SideEffect,
    StandardErrorCode, StandardScope, StreamEvent,
};
use north_operation_api::{InvocationContext, OperationRegistry, ScopeCheck};
use north_runtime::{Owner, PrincipalId, ScopeId};
use north_store_memory::Memory;
use raep_ports::{OperationHandler, OperationSpec, RuntimeFuture};
use schemars::generate::SchemaSettings;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{error::Error, num::NonZeroUsize, sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::mpsc};
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn Error>>;
const TOKEN: &str = "north-client-core-e2e-fixture-token-01";

#[derive(Clone)]
struct StreamModel(ModelRef, GenerationCapabilities);

#[async_trait]
impl Model for StreamModel {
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
        let (tx, rx) = mpsc::channel(8);
        tokio::spawn(async move {
            let _ = tx.send(Ok(StreamEvent::TextStart { index: 0 })).await;
            for chunk in ["core-", "e2e"] {
                let text = chunk.to_owned();
                let _ = tx.send(Ok(StreamEvent::TextDelta { index: 0, text })).await;
            }
            let _ = tx.send(Ok(StreamEvent::Finish(FinishReason::Stop))).await;
        });
        Ok(Box::pin(stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        })))
    }
}

struct DoubleOp(OperationContractId);

impl OperationSpec<north_domain::NorthDomain> for DoubleOp {
    type Input = u32;
    type Output = u32;
    fn descriptor(&self) -> OperationDescriptor {
        let schema_gen = || SchemaSettings::draft2020_12().into_generator();
        OperationDescriptor {
            id: self.0.clone(),
            scope: Scope::Extension(self.0.name.clone()),
            title: "Double".to_owned(),
            description: None,
            input_schema: schema_gen().into_root_schema_for::<u32>().into(),
            output_schema: SchemaSettings::draft2020_12()
                .for_serialize()
                .into_generator()
                .into_root_schema_for::<u32>()
                .into(),
            resources: vec![ResourceKind::Session],
            requires: CapabilitySet::new(),
            side_effect: SideEffect::ReadOnly,
            mode: InvocationMode::Immediate,
            idempotency: Idempotency::Natural,
        }
    }
}

impl OperationHandler<north_domain::NorthDomain> for DoubleOp {
    fn invoke<'a>(
        &'a self,
        _: &'a InvocationContext,
        _: &'a ResourceRef,
        input: u32,
    ) -> RuntimeFuture<'a, InvocationOutcome<u32>> {
        Box::pin(async move { Ok(InvocationOutcome::Returned(input.saturating_mul(2))) })
    }
}

fn join_text(message: &Message) -> String {
    let mut out = String::new();
    for part in &message.parts {
        if let Part::Text(t) = part {
            out.push_str(&t.text);
        }
    }
    out
}

async fn run_cli_consumer(origin: &str, contract: &OperationContractId) -> Check<String> {
    let transport = NativeTransport::websocket(origin, TOKEN)?;
    let mut client =
        NorthClient::connect_with(&transport, ClientConfig::default(), SystemClock).await?;
    assert!(client.discover().await?.operation(contract).is_some());
    let sse = NativeTransport::http_sse(origin, TOKEN)?;
    let sse_err = NorthClient::connect_with(&sse, ClientConfig::default(), SystemClock)
        .await
        .err()
        .ok_or("expected north-daemon websocket_only rejection for HTTP+SSE")?;
    assert!(matches!(
        sse_err,
        ClientCoreError::Connect(raep_client::ConnectError::Carrier(NetworkError::Status(
            404
        )))
    ));
    let binding = client.create_session(NorthSessionTarget::Service).await?;
    let out: InvocationOutcome<u32> = client
        .invoke_typed(TypedInvocation::new(
            contract.clone(),
            ResourceRef::Session(binding.session.clone()),
            21_u32,
        ))
        .await?;
    assert_eq!(out, InvocationOutcome::Returned(42_u32));
    let exec = client
        .submit(SubmissionRequest::new(Message::user("hello")))
        .await?;
    let mut text = String::new();
    while let Some(DeliveryItem::Event(ev)) = client.next_delivery().await? {
        match &ev.envelope.message {
            Event::Message(obs) if obs.execution == exec => {
                if let NorthMessageEvent::Stream(StreamEvent::TextDelta { text: d, .. }) =
                    &obs.value
                {
                    text.push_str(d);
                }
            }
            Event::Execution(p) if p.execution_id == exec && p.observation.is_terminal() => {
                client.confirm(ev.confirm)?;
                let _ = client.acknowledge().await?;
                break;
            }
            _ => {}
        }
        client.confirm(ev.confirm)?;
    }
    client.close_session().await?;
    client.shutdown().await?;
    Ok(text)
}

async fn run_ui_consumer(origin: &str, allow_ops: &AtomicBool) -> Check<(String, usize)> {
    let transport = NativeTransport::websocket(origin, TOKEN)?;
    let mut client =
        NorthClient::connect_with(&transport, ClientConfig::default(), SystemClock).await?;
    let binding = client.create_session(NorthSessionTarget::Service).await?;
    let exec = client
        .submit(SubmissionRequest::new(Message::user("ui-hello")))
        .await?;
    let mut tracker = ExecutionTracker::new(TrackerLimits::default());
    tracker.record_accepted(exec.clone())?;
    let nz = |n| NonZeroUsize::new(n).unwrap_or(NonZeroUsize::MIN);
    let mut assembler = MessageAssembler::new(&binding, nz(4), nz(16_384));
    let mut transcript = String::new();
    while let Some(DeliveryItem::Event(ev)) = client.next_delivery().await? {
        tracker.apply_event(&ev.envelope.message)?;
        if let Some(done) = assembler.apply(&ev)? {
            transcript.push_str(&join_text(&done.value.message));
        }
        let settled = tracker
            .execution(&exec)
            .is_some_and(|e| matches!(e.phase, ExecutionPhase::Settled(_)));
        client.confirm(ev.confirm)?;
        if settled {
            let _ = client.acknowledge().await?;
            break;
        }
    }
    let session = binding.session;
    let _ = client.detach().await?;
    let _ = client
        .reconnect_with(&transport, session.clone(), AttachAccess::AcquireController)
        .await?;
    allow_ops.store(false, Ordering::SeqCst);
    let contract = OperationContractId {
        name: ExtensionName::new("fixture.double")?,
        version: ContractVersion::new("1")?,
    };
    let err = client
        .invoke_typed::<u32, u32>(TypedInvocation::new(
            contract,
            ResourceRef::Session(session),
            3_u32,
        ))
        .await
        .err()
        .ok_or("expected host Forbidden after grant revocation")?;
    assert!(matches!(
        err,
        north_client::ClientCoreError::Rejected(rej)
            if rej.standard_code() == Some(StandardErrorCode::Forbidden)
    ));
    client.close_session().await?;
    client.shutdown().await?;
    Ok((transcript, tracker.active_count()))
}

#[tokio::test]
async fn dual_consumers_work_end_to_end_against_real_daemon() -> Check {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    drop(listener);
    let allow_ops = Arc::new(AtomicBool::new(true));
    let gate = allow_ops.clone();
    let contract = OperationContractId {
        name: ExtensionName::new("fixture.double")?,
        version: ContractVersion::new("1")?,
    };
    let mut ops = OperationRegistry::new(2, 16_384, 16_384);
    ops.register(DoubleOp(contract.clone()))?;
    let stop = CancellationToken::new();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let settings = RuntimeSettings {
        listen: addr,
        bearer: TOKEN.to_owned(),
        owner: Owner::new(PrincipalId::new("client-core")?, ScopeId::new("e2e")?),
        parallelism: NonZeroUsize::new(2).unwrap_or(NonZeroUsize::MIN),
        recovery_bound: NonZeroUsize::new(8).unwrap_or(NonZeroUsize::MIN),
    };
    let model = StreamModel(
        ModelRef::new(ProviderId::new("fixture")?, ModelId::new("stream")?),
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
            Ok((ops, move |check: &ScopeCheck| {
                gate.load(Ordering::SeqCst)
                    || matches!(check.scope, Scope::Standard(StandardScope::Discover))
            }))
        },
    );
    let origin = format!("http://{addr}");
    let run_clients = async {
        let result = tokio::time::timeout(Duration::from_secs(15), async {
            ready_rx.await?;
            assert_eq!(run_cli_consumer(&origin, &contract).await?, "core-e2e");
            let (ui_text, active) = run_ui_consumer(&origin, &allow_ops).await?;
            assert_eq!(ui_text, "core-e2e");
            assert_eq!(active, 0);
            Ok::<_, Box<dyn Error>>(())
        })
        .await;
        stop.cancel();
        result
    };
    let joined = Box::pin(async { tokio::join!(server, run_clients) });
    let (s, c) = tokio::time::timeout(Duration::from_secs(20), joined).await?;
    s?;
    c??;
    Ok(())
}
