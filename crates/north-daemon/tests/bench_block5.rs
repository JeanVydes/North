//! Reproducible Block 5 runtime and daemon benchmarks (W17), decoupled from provider latency.
//!
//! Run explicitly in release mode:
//! `cargo test --release --locked -p north-daemon --test bench_block5 -- --ignored --nocapture`
#![cfg(target_os = "linux")]

#[path = "bench_block5/helpers.rs"]
mod helpers;

use std::{
    collections::HashSet,
    error::Error,
    net::SocketAddr,
    time::{Duration, Instant},
};

use helpers::{FastModel, nz, stats};
use norte_core::{GenerationCapabilities, ModelId, ModelRef, ProviderId};
use north_daemon::{RuntimeSettings, run};
use north_domain::{
    AttachAccess, AttachRequest, ClientId, Domain, Envelope, Frame, FrameId, InvocationId, Message,
    Negotiate, NorthDomain, NorthSessionTarget, Request, Response, SessionTarget, SubmitRequest,
};
use north_operation_api::OperationRegistry;
use north_runtime::{
    Admission, Cursor, ExecutionId, Fingerprint, Observation, Outcome, Owner, PrincipalId,
    RequestKey, ScopeId, Store, Submission,
    supervisor::{GenerationPolicy, Supervisor, admit_behavior},
};
use north_store_memory::{Memory, PersistentMemory};
use raep_client::{Client, Delivery};
use raep_net::{Endpoint, NetworkCarrier};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn Error>>;
const TOKEN: &str = "north-block5-benchmark-fixture-token-01";
const WARMUP: usize = 16;
const SAMPLES: usize = 64;

async fn bench_store<S: Store + Send + Sync + 'static>(name: &str, store: S) -> Check {
    let owner = Owner::new(PrincipalId::new("bench")?, ScopeId::new("b5")?);
    let policy = GenerationPolicy {
        max_admissions_per_session_generation: nz(16),
        max_sessionless_admissions_per_generation: nz(16),
        max_closed_sessions_per_generation: nz(16),
        max_retained_bytes_per_generation: None,
        max_generation_age: None,
    };
    let stop = CancellationToken::new();
    let (sup, worker) =
        Supervisor::start_with_policy(store, &owner, nz(4), nz(4), Some(policy), stop.clone())
            .await?;
    let mut cold = 0u128;
    let mut samples = Vec::with_capacity(SAMPLES);
    for i in 0..(WARMUP + SAMPLES) {
        let t0 = Instant::now();
        let key = format!("{name}-{i}");
        let req = Submission::new(
            None,
            RequestKey::new(key.clone())?,
            Fingerprint::new("fp")?,
            ExecutionId::new(key)?,
        );
        let (Admission::Fresh(id), _) =
            admit_behavior(&sup, &owner, req, |_, _, _| Ok::<_, ()>(async {})).await?
        else {
            return Err("expected fresh".into());
        };
        let mut cursor = Cursor::new(0);
        loop {
            match sup.observations().next(&owner, &id, cursor).await? {
                Some((_, Observation::Terminal(Outcome::Completed))) => break,
                Some((next, _)) => cursor = next,
                None => tokio::task::yield_now().await,
            }
        }
        let elapsed = t0.elapsed().as_micros();
        if i == 0 {
            cold = elapsed;
        } else if i >= WARMUP {
            samples.push(elapsed);
        }
        if i % 16 == 15 {
            sup.reclaim_eligible(&owner).await?;
        }
    }
    stats(name, samples, cold);
    stop.cancel();
    drop(sup);
    worker.await??;
    Ok(())
}

async fn exchange(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    request: Request,
) -> Check<Response> {
    let id = client
        .send(Envelope::new(FrameId::generate(), 0, (), request))
        .await?;
    loop {
        let item = client.receive().await?.ok_or("eof")?;
        if matches!(item.delivery, Delivery::Deliver { .. }) {
            client.confirm_processed(&item)?;
        }
        match item.frame {
            Frame::Response(r) => {
                assert_eq!(r.header.metadata.request, id);
                return Ok(r.message);
            }
            Frame::Event(_) => {}
            _ => return Err("unexpected frame".into()),
        }
    }
}

async fn connect_and_attach(
    addr: SocketAddr,
) -> Check<(
    Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    north_domain::Attachment,
)> {
    let endpoint = Endpoint::new(&format!("http://{addr}"), TOKEN)?;
    let offer = Negotiate {
        client: ClientId::generate(),
        domain: NorthDomain::identity()?,
        capabilities: vec![],
    };
    let mut client = Client::connect(endpoint.websocket::<NorthDomain>().await?, offer, 16).await?;
    let Response::Attached(binding) = exchange(
        &mut client,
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
    Ok((client, binding))
}

async fn bench_daemon_ws(addr: SocketAddr) -> Check {
    let (mut client, binding) = connect_and_attach(addr).await?;
    let mut cold = 0u128;
    let mut samples = Vec::with_capacity(SAMPLES);
    let mut settled = HashSet::new();
    for i in 0..(WARMUP + SAMPLES) {
        let t0 = Instant::now();
        let req_id = client
            .send(Envelope::new(
                FrameId::generate(),
                0,
                (),
                Request::Submit(SubmitRequest {
                    attachment: binding.attachment.clone(),
                    invocation: InvocationId::generate(),
                    message: Message::user("ping"),
                }),
            ))
            .await?;
        let mut exec_id = None;
        loop {
            let item = tokio::time::timeout(Duration::from_secs(5), client.receive())
                .await??
                .ok_or("eof")?;
            if matches!(item.delivery, Delivery::Deliver { .. }) {
                client.confirm_processed(&item)?;
            }
            match item.frame {
                Frame::Response(r) => {
                    assert_eq!(r.header.metadata.request, req_id);
                    let Response::Accepted(acc) = r.message else {
                        return Err("expected accepted".into());
                    };
                    exec_id = Some(acc.execution);
                }
                Frame::Event(env) => {
                    if let north_domain::Event::Execution(p) = env.message
                        && p.observation.is_terminal()
                    {
                        settled.insert(p.execution_id);
                    }
                }
                _ => return Err("unexpected frame".into()),
            }
            if let Some(ref id) = exec_id
                && settled.remove(id)
            {
                break;
            }
        }
        client.acknowledge_confirmed(0).await?;
        let elapsed = t0.elapsed().as_micros();
        if i == 0 {
            cold = elapsed;
        } else if i >= WARMUP {
            samples.push(elapsed);
        }
    }
    stats("daemon_ws_submit_stream_terminal", samples, cold);
    client.shutdown().await?;
    Ok(())
}

#[tokio::test]
#[ignore = "reproducible Block 5 benchmark; run explicitly in release mode"]
async fn block5_runtime_and_daemon_benchmarks() -> Check {
    bench_store("memory_admit_settle", Memory::new()).await?;
    let dir = tempfile::tempdir()?;
    bench_store(
        "persistent_memory_admit_settle",
        PersistentMemory::open(dir.path(), None)?,
    )
    .await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    drop(listener);
    let stop = CancellationToken::new();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let settings = RuntimeSettings {
        listen: addr,
        bearer: TOKEN.to_owned(),
        owner: Owner::new(PrincipalId::new("bench")?, ScopeId::new("b5")?),
        parallelism: nz(2),
        recovery_bound: nz(8),
    };
    let model = FastModel(
        ModelRef::new(ProviderId::new("bench")?, ModelId::new("fast")?),
        GenerationCapabilities::default(),
    );
    let task = tokio::spawn({
        let stop = stop.clone();
        async move {
            run(
                settings,
                Memory::new(),
                model,
                [1; 32],
                north_agents::empty_registry(),
                stop.cancelled_owned(),
                |_| {
                    let _ = ready_tx.send(());
                    Ok((
                        OperationRegistry::new(4, 1024, 1024),
                        |_: &north_operation_api::ScopeCheck| false,
                    ))
                },
            )
            .await
            .map_err(|e| e.to_string())
        }
    });
    ready_rx.await?;
    bench_daemon_ws(addr).await?;
    stop.cancel();
    task.await?.map_err(std::io::Error::other)?;
    Ok(())
}
