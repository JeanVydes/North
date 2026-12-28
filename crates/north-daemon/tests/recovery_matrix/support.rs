//! Shared loopback helpers and deterministic streaming model for B3-02 recovery tests.

use std::{
    error::Error,
    net::SocketAddr,
    num::NonZeroUsize,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use futures_util::stream;
use norte_core::{
    ContinuityAdapter, FinishReason, GenerationCapabilities, Model, ModelId, ModelRef,
    ModelRequest, ModelStream, ProviderId, StreamEvent, no_continuity::NoContinuity,
};
use north_daemon::{RuntimeSettings, run, run_with_journal};
use north_domain::{
    AdvertisedCapability, AttachAccess, AttachRequest, Attachment, ClientId, Domain, Envelope,
    Frame, FrameId, InvocationId, Negotiate, NorthDomain, Request, Response, StandardCapability,
    StreamPosition,
};
use north_operation_api::{OperationRegistry, ScopeCheck};
use north_runtime::{Owner, PrincipalId, ScopeId};
use north_store_memory::{Memory, PersistentMemory};
use raep_client::{Client, Processed};
use raep_memory::PersistentJournal;
use raep_net::{Endpoint, NetworkCarrier};
use tokio::{net::TcpListener, sync::mpsc};
use tokio_util::sync::CancellationToken;

pub(super) type Check<T = ()> = Result<T, Box<dyn Error>>;
pub(super) const TOKEN: &str = "north-b3-02-recovery-matrix-token-001";
pub(super) const TIMEOUT: Duration = Duration::from_secs(10);

pub(super) fn nz(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).unwrap_or(NonZeroUsize::MIN)
}

#[derive(Clone)]
pub(super) struct CountingModel {
    reference: ModelRef,
    caps: GenerationCapabilities,
    pub(super) calls: Arc<AtomicUsize>,
    chunks: &'static [&'static str],
}

impl CountingModel {
    pub(super) fn new(calls: Arc<AtomicUsize>) -> Check<Self> {
        Ok(Self {
            reference: ModelRef::new(ProviderId::new("fixture")?, ModelId::new("recovery")?),
            caps: GenerationCapabilities::default(),
            calls,
            chunks: &["alpha-", "beta-", "gamma"],
        })
    }
}

#[async_trait]
impl Model for CountingModel {
    fn reference(&self) -> &ModelRef {
        &self.reference
    }
    fn capabilities(&self) -> &GenerationCapabilities {
        &self.caps
    }
    fn continuity(&self) -> &dyn ContinuityAdapter {
        &NoContinuity
    }
    async fn stream(&self, _: ModelRequest) -> norte_core::Result<ModelStream> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::channel(8);
        let chunks = self.chunks;
        tokio::spawn(async move {
            let _ = tx.send(Ok(StreamEvent::TextStart { index: 0 })).await;
            for chunk in chunks {
                let _ = tx
                    .send(Ok(StreamEvent::TextDelta {
                        index: 0,
                        text: (*chunk).to_owned(),
                    }))
                    .await;
            }
            let _ = tx.send(Ok(StreamEvent::Finish(FinishReason::Stop))).await;
        });
        Ok(Box::pin(stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        })))
    }
}

pub(super) struct RunningDaemon {
    pub(super) addr: SocketAddr,
    pub(super) stop: CancellationToken,
    pub(super) task: tokio::task::JoinHandle<Result<(), String>>,
}

impl RunningDaemon {
    pub(super) async fn shutdown(self) -> Check {
        self.stop.cancel();
        let res = tokio::time::timeout(TIMEOUT, self.task).await?;
        res?.map_err(std::io::Error::other)?;
        Ok(())
    }
}

fn settings(addr: SocketAddr, scope: &str) -> Check<RuntimeSettings> {
    Ok(RuntimeSettings {
        listen: addr,
        bearer: TOKEN.to_owned(),
        owner: Owner::new(PrincipalId::new("alice")?, ScopeId::new(scope)?),
        parallelism: nz(2),
        recovery_bound: nz(8),
    })
}

async fn free_addr() -> Check<SocketAddr> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    drop(listener);
    Ok(addr)
}

pub(super) async fn start_volatile(model: CountingModel) -> Check<RunningDaemon> {
    let addr = free_addr().await?;
    let cfg = settings(addr, "b3-vol")?;
    let stop = CancellationToken::new();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let server_stop = stop.clone();
    let task = tokio::spawn(async move {
        run(
            cfg,
            Memory::new(),
            model,
            [1; 32],
            north_agents::empty_registry(),
            server_stop.cancelled_owned(),
            |_| {
                let _ = ready_tx.send(());
                Ok((OperationRegistry::new(4, 1024, 1024), |_: &ScopeCheck| {
                    false
                }))
            },
        )
        .await
        .map_err(|e| e.to_string())
    });
    tokio::time::timeout(TIMEOUT, ready_rx).await??;
    Ok(RunningDaemon { addr, stop, task })
}

pub(super) async fn start_durable(
    store_dir: &Path,
    journal_dir: &Path,
    replay_events: usize,
    model: CountingModel,
) -> Check<RunningDaemon> {
    let addr = free_addr().await?;
    let cfg = settings(addr, "b3-dur")?;
    let store = PersistentMemory::open(store_dir, None)?;
    let journal = Arc::new(PersistentJournal::<NorthDomain>::open(
        journal_dir,
        nz(replay_events),
        nz(16),
    )?);
    let stop = CancellationToken::new();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let server_stop = stop.clone();
    let task = tokio::spawn(async move {
        run_with_journal(
            cfg,
            store,
            model,
            [2; 32],
            north_agents::empty_registry(),
            None,
            Some(journal),
            server_stop.cancelled_owned(),
            |_| {
                let _ = ready_tx.send(());
                Ok((OperationRegistry::new(4, 1024, 1024), |_: &ScopeCheck| {
                    false
                }))
            },
        )
        .await
        .map_err(|e| e.to_string())
    });
    tokio::time::timeout(TIMEOUT, ready_rx).await??;
    Ok(RunningDaemon { addr, stop, task })
}

pub(super) async fn connect_as(
    addr: SocketAddr,
    client_id: ClientId,
    durable: bool,
) -> Check<Client<NorthDomain, NetworkCarrier<NorthDomain>>> {
    let ep = Endpoint::new(&format!("http://{addr}"), TOKEN)?;
    let capabilities = if durable {
        vec![AdvertisedCapability::Known(
            StandardCapability::DurableRecovery,
        )]
    } else {
        vec![]
    };
    let offer = Negotiate {
        client: client_id,
        domain: NorthDomain::identity()?,
        capabilities,
    };
    Ok(Client::connect(ep.websocket::<NorthDomain>().await?, offer, 16).await?)
}

pub(super) async fn send_req(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    req: Request,
) -> Check<Response> {
    let id = client
        .send(Envelope::new(FrameId::generate(), 0, (), req))
        .await?;
    loop {
        let item = client.receive().await?.ok_or("eof before response")?;
        if let Frame::Response(resp) = item.frame {
            assert_eq!(resp.header.metadata.request, id);
            return Ok(resp.message);
        }
    }
}

pub(super) async fn attach_expect(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    target: north_domain::SessionTarget,
    access: AttachAccess,
    after: Option<StreamPosition>,
) -> Check<Attachment> {
    let resp = send_req(
        client,
        Request::Attach(AttachRequest {
            target,
            access,
            invocation: InvocationId::generate(),
            after,
        }),
    )
    .await?;
    match resp {
        Response::Attached(binding) => Ok(binding),
        other => Err(format!("expected attached, got {other:?}").into()),
    }
}

pub(super) async fn next_event(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
) -> Check<(u64, Processed<NorthDomain>, north_domain::Event)> {
    loop {
        let item = tokio::time::timeout(TIMEOUT, client.receive())
            .await?
            .map_err(Box::<dyn Error>::from)?
            .ok_or("eof waiting for event")?;
        if let Frame::Event(ev) = item.frame.clone() {
            let seq = match item.delivery {
                raep_client::Delivery::Deliver { sequence } => sequence,
                other => return Err(format!("unexpected delivery {other:?}").into()),
            };
            return Ok((seq, item, ev.message));
        }
    }
}

pub(super) async fn drain_to_terminal(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    execution: &north_domain::ExecutionId,
    confirm: bool,
) -> Check<Vec<u64>> {
    let mut seqs = Vec::new();
    loop {
        let (seq, processed, event) = next_event(client).await?;
        seqs.push(seq);
        if confirm {
            client.confirm_processed(&processed)?;
        }
        if let north_domain::Event::Execution(payload) = event
            && &payload.execution_id == execution
            && matches!(
                payload.observation,
                north_domain::ExecutionObservation::Lifecycle(
                    north_domain::ExecutionLifecycle::Settled { .. }
                )
            )
        {
            return Ok(seqs);
        }
    }
}
