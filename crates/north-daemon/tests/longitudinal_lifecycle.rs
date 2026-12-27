//! Real daemon lifecycle over [`PersistentMemory`] across restart recovery.
#![cfg(target_os = "linux")]

use std::{
    num::NonZeroUsize,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use norte_core::{
    ContinuityAdapter, GenerationCapabilities, Model, ModelId, ModelRef, ModelRequest, ModelStream,
    ProviderId, no_continuity::NoContinuity,
};
use north_daemon::{RuntimeSettings, run};
use north_domain::{
    AttachAccess, AttachRequest, ClientId, Domain, Envelope, Frame, FrameId, InvocationId,
    Negotiate, NorthDomain, NorthSessionTarget, Request, Response, SessionTarget,
};
use north_operation_api::OperationRegistry;
use north_runtime::{Owner, PrincipalId, ScopeId};
use north_store_memory::{Durability, PersistentMemory};
use raep_client::Client;
use raep_net::{Endpoint, NetworkCarrier};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;
const TOKEN: &str = "loopback-test-persistent-memory-token";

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

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Check<Self> {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("daemon-persist-{}-{nanos}", std::process::id()));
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

async fn connect(
    addr: std::net::SocketAddr,
) -> Check<Client<NorthDomain, NetworkCarrier<NorthDomain>>> {
    let endpoint = Endpoint::new(&format!("http://{addr}"), TOKEN)?;
    let offer = Negotiate {
        client: ClientId::generate(),
        domain: NorthDomain::identity()?,
        capabilities: Vec::new(),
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
    let Frame::Response(response) = client.receive().await?.ok_or("no reply")?.frame else {
        return Err("not a response".into());
    };
    assert_eq!(id, response.header.metadata.request);
    Ok(response.message)
}

async fn run_phase(
    dir: &std::path::Path,
    target: SessionTarget,
    access: AttachAccess,
) -> Check<north_domain::SessionId> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let listen = listener.local_addr()?;
    drop(listener);
    let settings = RuntimeSettings {
        listen,
        bearer: TOKEN.to_owned(),
        owner: Owner::new(PrincipalId::new("alice")?, ScopeId::new("life")?),
        parallelism: NonZeroUsize::new(2).ok_or("parallelism")?,
        recovery_bound: NonZeroUsize::new(8).ok_or("recovery")?,
    };
    let model = Idle(
        ModelRef::new(ProviderId::new("test")?, ModelId::new("idle")?),
        GenerationCapabilities::default(),
    );
    let store = PersistentMemory::open(dir, None)?;
    assert_eq!(store.durability(), Durability::Persistent);
    let stop = CancellationToken::new();
    let (ready, start) = tokio::sync::oneshot::channel();
    let server = run(
        settings,
        store,
        model,
        [1; 32],
        north_agents::empty_registry(),
        stop.clone().cancelled_owned(),
        |_| {
            ready.send(()).map_err(|()| "ready closed")?;
            Ok((
                OperationRegistry::new(16, 1024, 1024),
                |_: &north_operation_api::ScopeCheck| false,
            ))
        },
    );
    let client = async {
        let out = tokio::time::timeout(Duration::from_secs(10), async {
            start.await?;
            let mut client = connect(listen).await?;
            let attach = AttachRequest {
                target,
                access,
                invocation: InvocationId::generate(),
                after: None,
            };
            let Response::Attached(binding) =
                exchange(&mut client, Request::Attach(attach)).await?
            else {
                return Err::<_, Box<dyn std::error::Error>>("expected attached".into());
            };
            client.shutdown().await?;
            Ok(binding.session)
        })
        .await;
        stop.cancel();
        out
    };
    let (server, client) = Box::pin(tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(server, client)
    }))
    .await?;
    server?;
    client?
}

#[tokio::test]
async fn daemon_restarts_over_persistent_memory_and_preserves_session() -> Check {
    let dir = TempDir::new()?;
    let sid = run_phase(
        &dir.0,
        SessionTarget::Create(NorthSessionTarget::Service),
        AttachAccess::AcquireController,
    )
    .await?;
    let sid2 = run_phase(
        &dir.0,
        SessionTarget::Existing(sid.clone()),
        AttachAccess::Observe,
    )
    .await?;
    assert_eq!(sid2, sid);
    Ok(())
}
