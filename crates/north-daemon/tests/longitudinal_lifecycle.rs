//! Integrated North (`PersistentMemory`) + RAEP (`PersistentJournal`) restart
//! recovery and delayed-observation-worker reclamation barrier tests.
#![cfg(target_os = "linux")]

use std::{
    num::NonZeroUsize,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use norte_core::{
    ContinuityAdapter, FinishReason, GenerationCapabilities, Model, ModelId, ModelRef,
    ModelRequest, ModelStream, ProviderId, StreamEvent, no_continuity::NoContinuity,
};
use north_daemon::{RuntimeSettings, run_with_journal};
use north_domain::{
    AttachAccess, AttachRequest, ClientId, Domain, Envelope, Frame, FrameId, InvocationId, Message,
    Negotiate, NorthDomain, NorthSessionTarget, Request, Response, SessionTarget, SubmitRequest,
};
use north_operation_api::OperationRegistry;
use north_runtime::{Owner, PrincipalId, ScopeId, Store, supervisor::GenerationPolicy};
use north_store_memory::PersistentMemory;
use raep_client::{Client, Delivery};
use raep_memory::PersistentJournal;
use raep_net::{Endpoint, NetworkCarrier};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;
const TOKEN: &str = "loopback-test-integrated-b4-recovery-tok";

struct CountingModel(ModelRef, GenerationCapabilities, Arc<AtomicUsize>);

#[async_trait::async_trait]
impl Model for CountingModel {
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
        self.2.fetch_add(1, Ordering::SeqCst);
        let events = vec![
            Ok(StreamEvent::TextDelta {
                index: 0,
                text: "hello ".to_owned(),
            }),
            Ok(StreamEvent::TextDelta {
                index: 0,
                text: "world".to_owned(),
            }),
            Ok(StreamEvent::Finish(FinishReason::Stop)),
        ];
        Ok(Box::pin(futures_util::stream::iter(events)))
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Check<Self> {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("b4-int-{label}-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn nz(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).unwrap_or(NonZeroUsize::MIN)
}

async fn connect(
    addr: std::net::SocketAddr,
) -> Check<Client<NorthDomain, NetworkCarrier<NorthDomain>>> {
    let endpoint = Endpoint::new(&format!("http://{addr}"), TOKEN)?;
    let offer = Negotiate {
        client: ClientId::generate(),
        domain: NorthDomain::identity()?,
        capabilities: vec![raep_types::AdvertisedCapability::Known(
            raep_types::StandardCapability::DurableRecovery,
        )],
    };
    Ok(Client::connect(endpoint.websocket::<NorthDomain>().await?, offer, 16).await?)
}

async fn exchange(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    request: Request,
) -> Check<Response> {
    let id = client
        .send(Envelope::new(FrameId::generate(), 0, (), request))
        .await?;
    loop {
        match client.receive().await?.ok_or("closed")?.frame {
            Frame::Response(response) => {
                assert_eq!(id, response.header.metadata.request);
                return Ok(response.message);
            }
            Frame::Event(_) => {}
            _ => return Err("unexpected frame".into()),
        }
    }
}

async fn start_daemon(
    store_dir: &std::path::Path,
    journal_dir: &std::path::Path,
    calls: Arc<AtomicUsize>,
    policy: GenerationPolicy,
) -> Check<(
    std::net::SocketAddr,
    CancellationToken,
    tokio::sync::oneshot::Receiver<()>,
    tokio::task::JoinHandle<Result<(), String>>,
)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let listen = listener.local_addr()?;
    drop(listener);
    let settings = RuntimeSettings {
        listen,
        bearer: TOKEN.to_owned(),
        owner: Owner::new(PrincipalId::new("alice")?, ScopeId::new("b4")?),
        parallelism: nz(2),
        recovery_bound: nz(8),
    };
    let model = CountingModel(
        ModelRef::new(ProviderId::new("test")?, ModelId::new("count")?),
        GenerationCapabilities::default(),
        calls,
    );
    let store = PersistentMemory::open(store_dir, None)?;
    let journal = Arc::new(PersistentJournal::<NorthDomain>::open(
        journal_dir,
        nz(128),
        nz(64),
    )?);
    let stop = CancellationToken::new();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn({
        let stop = stop.clone();
        async move {
            run_with_journal(
                settings,
                store,
                model,
                [1; 32],
                north_agents::empty_registry(),
                Some(policy),
                Some(journal),
                stop.cancelled_owned(),
                |_| {
                    let _ = ready_tx.send(());
                    Ok((
                        OperationRegistry::new(16, 1024, 1024),
                        |_: &north_operation_api::ScopeCheck| false,
                    ))
                },
            )
            .await
            .map_err(|error| error.to_string())
        }
    });
    Ok((listen, stop, ready_rx, task))
}

async fn drain_terminal(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    execution: &north_domain::ExecutionId,
) -> Check<(north_domain::StreamId, u64)> {
    let mut seen_seq = 0_u64;
    loop {
        let delivered = tokio::time::timeout(Duration::from_secs(5), client.receive())
            .await??
            .ok_or("eof")?;
        if let Frame::Event(env) = delivered.frame {
            if let Delivery::Deliver { sequence } = delivered.delivery {
                seen_seq = sequence;
            }
            if matches!(
                env.message,
                north_domain::Event::Execution(ref payload)
                    if payload.execution_id == *execution && payload.observation.is_terminal()
            ) {
                return Ok((env.header.metadata.position.stream, seen_seq));
            }
        }
    }
}

#[tokio::test]
async fn persistent_north_and_raep_recover_submission_once_without_losing_events() -> Check {
    let root = TempDir::new("north-raep")?;
    let store_dir = root.0.join("store");
    let journal_dir = root.0.join("journal");
    std::fs::create_dir_all(&store_dir)?;
    std::fs::create_dir_all(&journal_dir)?;
    let calls = Arc::new(AtomicUsize::new(0));
    let policy = GenerationPolicy {
        max_admissions_per_session_generation: nz(1),
        max_sessionless_admissions_per_generation: nz(1),
        max_closed_sessions_per_generation: nz(4),
        max_retained_bytes_per_generation: None,
        max_generation_age: None,
    };

    let (addr1, stop1, ready1, task1) =
        start_daemon(&store_dir, &journal_dir, calls.clone(), policy).await?;
    ready1.await?;
    let mut c1 = connect(addr1).await?;
    let Response::Attached(binding) = exchange(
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
        return Err("expected attach".into());
    };
    let submit = Request::Submit(SubmitRequest {
        attachment: binding.attachment.clone(),
        invocation: InvocationId::generate(),
        message: Message::user("hello"),
    });
    let Response::Accepted(accepted) = exchange(&mut c1, submit).await? else {
        return Err("expected accepted".into());
    };
    let (stream_id, seen_seq) = drain_terminal(&mut c1, &accepted.execution).await?;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(seen_seq >= 2);
    c1.shutdown().await?;
    stop1.cancel();
    task1.await?.map_err(std::io::Error::other)?;
    let owner = Owner::new(PrincipalId::new("alice")?, ScopeId::new("b4")?);
    let check_store = PersistentMemory::open(&store_dir, None)?;
    let wm = check_store
        .generation_watermarks(&owner)
        .await?
        .ok_or("missing watermarks")?;
    assert_eq!(wm.unacknowledged_observations, []);
    drop(check_store);
    // Respect RAEP's default 5s ownership lease before restarting with a new owner UUID.
    tokio::time::sleep(Duration::from_millis(5_200)).await;

    let (addr2, stop2, ready2, task2) =
        start_daemon(&store_dir, &journal_dir, calls.clone(), policy).await?;
    ready2.await?;
    let mut c2 = connect(addr2).await?;
    let after = Some(north_domain::StreamPosition {
        stream: stream_id,
        sequence: north_domain::Sequence::new(1).ok_or("bad seq")?,
    });
    let attach = Request::Attach(AttachRequest {
        target: SessionTarget::Existing(binding.session.clone()),
        access: AttachAccess::Observe,
        invocation: InvocationId::generate(),
        after,
    });
    let Response::Attached(reattached) = exchange(&mut c2, attach).await? else {
        return Err("expected reattach".into());
    };
    assert_eq!(
        reattached.high_water.map(north_domain::Sequence::get),
        Some(seen_seq)
    );
    let mut replayed = 0_u64;
    while replayed < seen_seq.saturating_sub(1) {
        let item = tokio::time::timeout(Duration::from_secs(5), c2.receive())
            .await??
            .ok_or("eof replay")?;
        if matches!(item.frame, Frame::Event(_)) {
            replayed = replayed.saturating_add(1);
        }
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    c2.shutdown().await?;
    stop2.cancel();
    task2.await?.map_err(std::io::Error::other)?;
    Ok(())
}
