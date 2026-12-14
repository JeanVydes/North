//! Stop after accepted work has produced durable text, then reopen by session ID only.
mod process;
mod witness;

use super::{super::WallMillis, FixturePort, Journal, restart};
use crate::{
    provider::{Provider, ProviderConfig},
    store::{bridge, bridge_schema},
    supervisor::Supervisor,
    wire::{Host, restart_server},
};
use north_runtime::{Owner, PrincipalId, ScopeId};
use raep_ports::{
    Authorizer, DurableSessionJournal, DurableStorageError, ExecutionControl, InvocationContext,
    RuntimeFuture,
};
use raep_types::{
    AgentId, AttachAccess, AttachMode, Attachment, Content, ContentPart, Envelope, ErrorCode,
    Event, ExecutionId, InvocationId, Message, MessageId, Request, Response, SessionId,
    SessionTarget, StandardErrorCode, SubmitRequest,
};
use restart::peer::Peer;
use std::{
    env,
    num::{NonZeroU64, NonZeroUsize},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;
const KEY: &str = "accepted-before-exit";

enum Boot {
    Original,
    Observe(SessionId),
}

#[test]
fn accepted_partial_after_exit() -> Check {
    let Some(directory) = env::var_os("NORTH_IN_FLIGHT_ROOT") else {
        return process::exercise();
    };
    let root = Path::new(&directory);
    let boot = process::boot(root)?;
    let address = env::var("NORTH_IN_FLIGHT_PORT")?.parse::<u16>()?;
    let json = r#"{"provider":"fixture","model":"demo","base_url":"http://127.0.0.1:PORT/",
        "route":"chat/completions","credential_env":"NORTH_PROVIDER_JOURNAL_TEST",
        "selection":{"mode":"explicit"}}"#
        .replace(":PORT/", &format!(":{address}/"));
    let config: ProviderConfig = serde_json::from_str(&json)?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(15), run(root, boot, config)).await?
        })
}

struct Fixture {
    owner: Owner,
    port: Arc<FixturePort>,
    supervisor: Supervisor,
}

async fn run(root: &Path, boot: Boot, config: ProviderConfig) -> Check {
    let owner = Owner::new(PrincipalId::new("alice")?, ScopeId::new("in-flight")?);
    let store = Arc::new(bridge_schema::open(&root.join("combined"), bridge::DDL)?);
    let binding = config.binding_fingerprint();
    let journal = Journal::shared(store.clone(), owner.clone(), binding);
    if matches!(boot, Boot::Original) {
        journal.advance_to(WallMillis(restart::now()?))?;
    }
    let port = Arc::new(FixturePort::new(journal));
    let stop = CancellationToken::new();
    let cap = NonZeroUsize::MIN;
    let (supervisor, worker) = Supervisor::start_guarded(
        store,
        Provider::open(config)?,
        &owner,
        cap,
        cap,
        stop.clone(),
    )
    .await?;
    let host = Arc::new(Host::new(owner.clone(), supervisor.clone(), binding)?);
    let control = Arc::new(Count {
        host: host.clone(),
        calls: AtomicUsize::new(0),
    });
    let (server, access) = restart_server(host, control.clone(), port.clone(), restart::BEARER)?;
    let connection = restart::negotiate(&server, &access).await?;
    let peer = Peer {
        server: &server,
        connection: &connection,
        access: &access,
    };
    let fixture = Fixture {
        owner,
        port,
        supervisor,
    };
    match boot {
        Boot::Original => fixture.original(root, &peer, &control).await?,
        Boot::Observe(session) => fixture.reopen(root, &peer, &session, &control).await?,
    }
    server.release_connection(connection.id());
    stop.cancel();
    worker.await??;
    assert_eq!(control.calls(), 0);
    Ok(())
}

impl Fixture {
    async fn original(
        &self,
        root: &Path,
        peer: &Peer<'_, impl Authorizer + Sync>,
        control: &Count,
    ) -> Check {
        let Response::Attached(view) = peer
            .attach(
                SessionTarget::Create(AgentId::new("north")?),
                AttachAccess::AcquireController,
            )
            .await?
        else {
            return Err("original controller attach failed".into());
        };
        assert_eq!(view.mode, AttachMode::Controller);
        assert!(view.high_water.is_none());
        let execution = submit(peer, &view).await?;
        let events = receive(peer, &view, 4).await?;
        assert_eq!(
            witness::verify(&events, &view.session, &execution, false)?,
            view.stream
        );
        witness::store(&self.port, &view.session, &execution, &events, false).await?;
        witness::host(self, &execution, false).await?;
        assert_eq!(control.calls(), 1);
        process::persist(root.join("original"), events).await?;
        // The parent still owns the live SSE socket and has not sent finish or EOF.
        std::process::exit(0);
    }

    async fn reopen(
        &self,
        root: &Path,
        peer: &Peer<'_, impl Authorizer + Sync>,
        session: &SessionId,
        control: &Count,
    ) -> Check {
        let view = self.take_observer(peer, session).await?;
        let events = receive(peer, &view, 6).await?;
        let first = events.first().ok_or("missing execution")?;
        let id = first
            .message
            .execution()
            .ok_or("missing execution binding")?;
        assert_eq!(witness::verify(&events, session, id, true)?, view.stream);
        witness::store(&self.port, session, id, &events, true).await?;
        witness::host(self, id, true).await?;
        assert_eq!(control.calls(), 0);
        let Response::Attached(controller) = peer
            .attach(
                SessionTarget::Existing(session.clone()),
                AttachAccess::AcquireController,
            )
            .await?
        else {
            return Err("replay controller attach rejected".into());
        };
        assert_eq!(controller.mode, AttachMode::Controller);
        assert_eq!(&controller.session, session);
        assert_eq!(controller.stream, view.stream);
        assert_eq!(&submit(peer, &controller).await?, id);
        assert_eq!(control.calls(), 0);
        witness::store(&self.port, session, id, &events, true).await?;
        witness::host(self, id, true).await?;
        process::persist(root.join("replayed"), events).await
    }

    async fn take_observer(
        &self,
        peer: &Peer<'_, impl Authorizer + Sync>,
        session: &SessionId,
    ) -> Check<Attachment> {
        let (token, expiry) = restart::lease(&self.port, session).await?;
        assert_eq!(
            self.port.acquire(session.as_str(), "contender", 1000).await,
            Err(DurableStorageError::LeaseHeld)
        );
        let target = || SessionTarget::Existing(session.clone());
        let Response::Rejected(error) = peer.attach(target(), AttachAccess::Observe).await? else {
            return Err("foreign live lease was bypassed".into());
        };
        assert_eq!(
            error.code,
            ErrorCode::Standard(StandardErrorCode::BackendFailure)
        );
        assert_eq!(restart::lease(&self.port, session).await?.0, token);
        self.port
            .work(move |journal| journal.advance_to(expiry))
            .await?;
        let Response::Attached(view) = peer.attach(target(), AttachAccess::Observe).await? else {
            return Err("new owner did not recover observer".into());
        };
        assert_eq!(view.mode, AttachMode::Observer);
        assert_eq!(&view.session, session);
        assert!(matches!(view.high_water.map(NonZeroU64::get), Some(4..=6)));
        assert!(restart::lease(&self.port, session).await?.0 > token);
        assert!(
            matches!(self.port.pending_work(session.as_str(), 8, token).await,
            Err(DurableStorageError::StaleOwner { fencing_token }) if fencing_token == token)
        );
        Ok(view)
    }
}

async fn submit(peer: &Peer<'_, impl Authorizer + Sync>, view: &Attachment) -> Check<ExecutionId> {
    let reply = peer
        .send(Request::Submit(SubmitRequest {
            attachment: view.attachment.clone(),
            invocation: InvocationId::new(KEY)?,
            message: Message {
                id: MessageId::new("same-input")?,
                content: Content::new(vec![ContentPart::Text("stream".into())])?,
            },
        }))
        .await?;
    let Response::Accepted(receipt) = reply else {
        return Err(format!("expected acceptance: {reply:?}").into());
    };
    Ok(receipt.execution)
}

async fn receive(
    peer: &Peer<'_, impl Authorizer + Sync>,
    view: &Attachment,
    count: usize,
) -> Check<Vec<Envelope<Event>>> {
    let mut trace = Vec::with_capacity(count);
    for _ in 0..count {
        let mut events = peer
            .server
            .next_events(peer.connection, &view.attachment, peer.access, 1)
            .await
            .map_err(|e| format!("event unavailable: {:?}", e.code))?;
        assert_eq!(events.len(), 1);
        let event = events.pop().ok_or("missing event")?;
        peer.server
            .record_emitted(
                peer.connection,
                &view.attachment,
                &event.header.metadata.position,
            )
            .map_err(|_| "invalid emitted observation")?;
        trace.push(event);
    }
    Ok(trace)
}

struct Count {
    host: Arc<Host>,
    calls: AtomicUsize,
}
impl Count {
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}
impl ExecutionControl for Count {
    fn submit<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        id: &'a SessionId,
        message: Message,
    ) -> RuntimeFuture<'a, ExecutionId> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.host.submit(ctx, id, message)
    }

    fn cancel<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        id: &'a ExecutionId,
    ) -> RuntimeFuture<'a, ()> {
        self.host.cancel(ctx, id)
    }
}
