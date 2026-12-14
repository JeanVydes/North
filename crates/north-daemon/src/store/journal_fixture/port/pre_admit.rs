//! Same-file crash witness. Stop inside the pinned protocol's real submit
//! callback after reservation but before delegating to the supervised host.
mod barrier;
mod process;

use super::{super::WallMillis, FixturePort, Journal, restart};
use crate::{
    provider::{Provider, ProviderConfig},
    store::{SqliteStore, bridge, bridge_schema},
    supervisor::Supervisor,
    wire::{Host, restart_server},
};
use north_runtime::{Owner, PrincipalId, ScopeId};
use raep_ports::{Authorizer, DurableSessionJournal, DurableStorageError};
use raep_server::{ConnectionContext, ProtocolServer};
use raep_types::{
    AgentId, AttachAccess, AttachMode, AttachRequest, Attachment, Content, ContentPart, Envelope,
    ErrorCode, Event, ExecutionId, ExecutionLifecycle, ExecutionObservation, ExecutionOutcome,
    FrameId, InvocationId, Message, MessageId, Request, Response, SessionId, SessionTarget,
    StandardErrorCode, SubmitRequest,
};
use std::{env, num::NonZeroUsize, path::Path, sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;
const OLD: &str = "reserved-before-exit";
const NEW: &str = "new-after-expiry";

enum Boot {
    Reserve,
    Reopen(SessionId),
}

#[test]
fn sealed_absence_after_exit() -> Check {
    let Some(dir) = env::var_os("NORTH_PRE_ADMIT_ROOT") else {
        return process::exercise();
    };
    let root = Path::new(&dir);
    let boot = process::boot(root)?;
    let address = env::var("NORTH_PRE_ADMIT_PORT")?.parse::<u16>()?;
    let source = r#"{"provider":"fixture","model":"demo","base_url":"http://127.0.0.1:PORT/",
        "route":"chat/completions","credential_env":"NORTH_PROVIDER_JOURNAL_TEST",
        "selection":{"mode":"explicit"}}"#
        .replace(":PORT/", &format!(":{address}/"));
    let config: ProviderConfig = serde_json::from_str(&source)?;
    let owner = Owner::new(PrincipalId::new("alice")?, ScopeId::new("guarded")?);
    let store = Arc::new(bridge_schema::open(&root.join("combined"), bridge::DDL)?);
    let journal = Journal::shared(store.clone(), owner.clone(), config.binding_fingerprint());
    if matches!(boot, Boot::Reserve) {
        journal.advance_to(WallMillis(restart::now()?))?;
    }
    let port = Arc::new(FixturePort::new(journal));
    let fixture = Fixture {
        owner,
        store,
        config,
        port,
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(15), fixture.run(root, boot)).await?
        })
}

struct Fixture {
    owner: Owner,
    store: Arc<SqliteStore>,
    config: ProviderConfig,
    port: Arc<FixturePort>,
}

impl Fixture {
    async fn run(self, root: &Path, boot: Boot) -> Check {
        let binding = self.config.binding_fingerprint();
        let stop = CancellationToken::new();
        let (supervisor, worker) = Supervisor::start_guarded(
            self.store,
            Provider::open(self.config)?,
            &self.owner,
            NonZeroUsize::MIN,
            NonZeroUsize::MIN,
            stop.clone(),
        )
        .await?;
        let host = Arc::new(Host::new(self.owner, supervisor, binding)?);
        let guard = Arc::new(barrier::Control::new(
            host.clone(),
            &boot,
            root,
            self.port.clone(),
        ));
        let (server, access) =
            restart_server(host, guard.clone(), self.port.clone(), restart::BEARER)?;
        let connection = restart::negotiate(&server, &access).await?;
        let peer = Peer {
            server: &server,
            connection: &connection,
            access: &access,
        };
        match boot {
            Boot::Reserve => {
                let target = SessionTarget::Create(AgentId::new("north")?);
                let view = peer.attach(target, AttachAccess::AcquireController).await?;
                peer.submit(&view, OLD).await?;
                return Err("reserved request escaped the crash barrier".into());
            }
            Boot::Reopen(session) => peer.resume(&self.port, &session, &guard, root).await?,
        }
        server.release_connection(connection.id());
        stop.cancel();
        worker.await??;
        Ok(())
    }
}

struct Peer<'a, A> {
    server: &'a ProtocolServer,
    connection: &'a ConnectionContext,
    access: &'a A,
}

impl<A: Authorizer + Sync> Peer<'_, A> {
    async fn send(&self, request: Request) -> Check<Response> {
        let id = FrameId::generate();
        let frame = Envelope::new(id.clone(), restart::now()?, (), request);
        let result = self
            .server
            .dispatch(self.connection, frame, self.access, restart::now()?)
            .await;
        assert_eq!(result.header.metadata.request, id);
        Ok(result.message)
    }

    async fn attach(&self, target: SessionTarget, access: AttachAccess) -> Check<Attachment> {
        let expected = if access == AttachAccess::Observe {
            AttachMode::Observer
        } else {
            AttachMode::Controller
        };
        let result = self
            .send(Request::Attach(AttachRequest {
                target,
                access,
                after: None,
                invocation: InvocationId::generate(),
            }))
            .await?;
        let Response::Attached(binding) = result else {
            return Err(format!("attach rejected: {result:?}").into());
        };
        assert_eq!(binding.mode, expected);
        assert!(binding.high_water.is_none());
        Ok(binding)
    }

    async fn submit(&self, binding: &Attachment, key: &str) -> Check<Response> {
        self.send(Request::Submit(SubmitRequest {
            attachment: binding.attachment.clone(),
            invocation: InvocationId::new(key)?,
            message: Message {
                id: MessageId::new("same-input")?,
                content: Content::new(vec![ContentPart::Text("stream".into())])?,
            },
        }))
        .await
    }

    async fn recover_observer(
        &self,
        port: &FixturePort,
        session: &SessionId,
        guard: &barrier::Control,
    ) -> Check {
        let (old, deadline) = restart::lease(port, session).await?;
        barrier::reserved(port, session).await?;
        assert_eq!(
            port.acquire(session.as_str(), "other", 1000).await,
            Err(DurableStorageError::LeaseHeld)
        );
        port.work(move |j| j.advance_to(deadline)).await?;
        let view = self
            .attach(
                SessionTarget::Existing(session.clone()),
                AttachAccess::Observe,
            )
            .await?;
        assert_eq!(&view.session, session);
        let (token, _) = restart::lease(port, session).await?;
        assert!(token > old);
        assert_eq!(guard.callbacks(), [barrier::Callback::Excluded]);
        let pending = port.pending_work(session.as_str(), 8, token).await?;
        assert_eq!(pending.submissions, []);
        assert_eq!(pending.executions, []);
        barrier::sealed(port, session, None).await?;
        Ok(())
    }

    async fn resume(
        &self,
        port: &FixturePort,
        session: &SessionId,
        guard: &barrier::Control,
        root: &Path,
    ) -> Check {
        self.recover_observer(port, session, guard).await?;
        let view = self
            .attach(
                SessionTarget::Existing(session.clone()),
                AttachAccess::AcquireController,
            )
            .await?;
        assert_eq!(&view.session, session);
        self.rejected(&view).await?;
        barrier::sealed(port, session, None).await?;
        process::before_fresh(root).await?;
        let Response::Accepted(job) = self.submit(&view, NEW).await? else {
            return Err("fresh invocation was not accepted".into());
        };
        self.complete(&view, &job.execution).await?;
        self.rejected(&view).await?;
        barrier::sealed(port, session, Some(job.execution)).await?;
        assert_eq!(
            guard.callbacks(),
            [barrier::Callback::Excluded, barrier::Callback::Started]
        );
        Ok(())
    }

    async fn rejected(&self, view: &Attachment) -> Check {
        let Response::Rejected(error) = self.submit(view, OLD).await? else {
            return Err("excluded key unexpectedly admitted".into());
        };
        assert_eq!(error.code, ErrorCode::Standard(StandardErrorCode::Conflict));
        Ok(())
    }

    async fn complete(&self, view: &Attachment, expected: &ExecutionId) -> Check {
        for _ in 0..16 {
            let mut events = self
                .server
                .next_events(self.connection, &view.attachment, self.access, 1)
                .await
                .map_err(|_| "event unavailable")?;
            let event = events.pop().ok_or("missing event")?;
            assert_eq!(event.message.execution(), Some(expected));
            self.server
                .record_emitted(
                    self.connection,
                    &view.attachment,
                    &event.header.metadata.position,
                )
                .map_err(|_| "cursor rejected")?;
            if event.message.is_terminal() {
                let Event::Execution(done) = event.message else {
                    return Err("wrong terminal".into());
                };
                assert!(matches!(
                    done.observation,
                    ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
                        outcome: ExecutionOutcome::Completed { .. }
                    })
                ));
                return Ok(());
            }
        }
        Err("fresh submission did not settle".into())
    }
}
