//! Same-owner replacement versus Cancel on RAEP's volatile dispatcher.
//! Not evidence of live grant revocation, durable fences or protected Respond.

mod fixture;
mod gate;

use super::{Access, Host, host::execution_id, limits, operations};
use gate::{Gate, Window};
use north_runtime::{Cursor, Observation, Outcome, Revision, Snapshot, State, Usage};
use raep_ports::Authenticator;
use raep_server::{ConnectionContext, ProtocolServer, RuntimeBinding};
use raep_types::{
    AttachAccess, AttachMode, AttachRequest, Attachment, AttachmentId, CancelRequest, ClientId,
    Content, ContentPart, Envelope, ErrorCode, ExecutionId, FrameId, InvocationId, Message,
    MessageId, Negotiate, Request, Response, SessionTarget, StandardErrorCode, SubmitRequest,
};
use std::sync::Arc;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;
const BEARER: &str = "test-only-bearer-for-two-controllers";

#[test]
fn takeover_before_reservation() -> Check {
    fixture::exercise(
        Window::Membership,
        "wire::authority::takeover_before_reservation",
    )
}

#[test]
fn takeover_after_admission() -> Check {
    fixture::exercise(
        Window::Admitted,
        "wire::authority::takeover_after_admission",
    )
}

struct Dispatcher {
    protocol: ProtocolServer,
    access: Access,
    host: Arc<Host>,
    gate: Arc<Gate>,
}

impl Dispatcher {
    fn new(host: Arc<Host>, window: Window) -> Check<Self> {
        let (registry, status) = operations::register(host.clone())?;
        let access = Access::new(BEARER, host.clone(), status, None)?;
        let gate = Arc::new(Gate::new(host.clone(), window));
        let binding = RuntimeBinding::new(
            Arc::new(access.clone()),
            host.clone(),
            gate.clone(),
            host.clone(),
            host.clone(),
            gate.clone(),
            registry,
        );
        let server = ProtocolServer::with_runtime(limits(None), binding)?;
        Ok(Self {
            protocol: server,
            access,
            host,
            gate,
        })
    }

    async fn connect(&self) -> Check<ConnectionContext> {
        let auth = self.access.authenticate(BEARER).await?;
        let offer = Negotiate {
            client: ClientId::generate(),
            capabilities: vec![],
        };
        let (connection, _) = self.protocol.negotiate(auth, offer, 0)?;
        Ok(connection)
    }

    async fn send(&self, peer: &ConnectionContext, request: Request) -> Response {
        let id = FrameId::generate();
        let frame = Envelope::new(id.clone(), 0, (), request);
        let reply = self.protocol.dispatch(peer, frame, &self.access, 0).await;
        assert_eq!(reply.header.metadata.request, id);
        reply.message
    }

    async fn attach(
        &self,
        peer: &ConnectionContext,
        prior: Option<&Attachment>,
    ) -> Check<Attachment> {
        let (target, access) = match prior {
            None => (
                SessionTarget::Create(self.host.agent.clone()),
                AttachAccess::AcquireController,
            ),
            Some(old) => (
                SessionTarget::Existing(old.session.clone()),
                AttachAccess::ReplaceController {
                    expected: old.attachment.clone(),
                },
            ),
        };
        let request = Request::Attach(AttachRequest {
            target,
            access,
            invocation: InvocationId::generate(),
            after: None,
        });
        let Response::Attached(binding) = self.send(peer, request).await else {
            return Err("expected controller binding".into());
        };
        assert_eq!(binding.mode, AttachMode::Controller);
        Ok(binding)
    }

    async fn submit(&self, peer: &ConnectionContext, old: &Attachment) -> Check<ExecutionId> {
        let request = Request::Submit(SubmitRequest {
            attachment: old.attachment.clone(),
            invocation: InvocationId::generate(),
            message: Message {
                id: MessageId::generate(),
                content: Content::new(vec![ContentPart::Text("wait".into())])?,
            },
        });
        let Response::Accepted(job) = self.send(peer, request).await else {
            return Err("expected accepted submission".into());
        };
        Ok(job.execution)
    }

    async fn snapshot(&self, job: &ExecutionId) -> Check<Snapshot> {
        Ok(self
            .host
            .supervisor
            .open_session_snapshot(&self.host.owner, &execution_id(job)?)
            .await?)
    }

    async fn verify_settlement(&self, job: &ExecutionId) -> Check<Snapshot> {
        let id = execution_id(job)?;
        let supervisor = &self.host.supervisor;
        let owner = &self.host.owner;
        let outcome = Outcome::Indeterminate;
        assert_eq!(
            supervisor.next(owner, &id, Cursor::new(0)).await?,
            Some((Cursor::new(1), Observation::Started))
        );
        assert_eq!(
            supervisor.next(owner, &id, Cursor::new(1)).await?,
            Some((Cursor::new(2), Observation::Terminal(outcome)))
        );
        assert_eq!(supervisor.next(owner, &id, Cursor::new(2)).await?, None);
        let snapshot = self.snapshot(job).await?;
        assert_eq!(snapshot.state(), State::Terminal(outcome));
        // Start, a single non-emitting Cancel, then exactly one settlement.
        assert_eq!(snapshot.revision(), Revision::new(3));
        assert_eq!(snapshot.cursor(), Cursor::new(2));
        assert_eq!(snapshot.usage(), Usage::default());
        Ok(snapshot)
    }
}

fn rejected(response: &Response, expected: StandardErrorCode) {
    let actual = match response {
        Response::Rejected(error) => Some(&error.code),
        _ => None,
    };
    assert_eq!(actual, Some(&ErrorCode::Standard(expected)), "{response:?}");
}

struct Race<'a> {
    server: &'a Dispatcher,
    first: &'a ConnectionContext,
    old: &'a Attachment,
    second: &'a ConnectionContext,
    job: &'a ExecutionId,
    invocation: InvocationId,
}

impl Race<'_> {
    fn cancel(&self, attachment: &AttachmentId) -> Request {
        Request::Cancel(CancelRequest {
            attachment: attachment.clone(),
            invocation: self.invocation.clone(),
            execution: self.job.clone(),
        })
    }

    async fn replace(&self, active: Snapshot) -> Check<Attachment> {
        let server = self.server;
        server.gate.parked().await;
        let replacement = server.attach(self.second, Some(self.old)).await?;
        assert_ne!(replacement.attachment, self.old.attachment);
        assert_eq!(replacement.session, self.old.session);
        let former = server
            .protocol
            .attachment(self.first, &self.old.attachment)
            .map_err(|_| "old controller lost its observer binding")?;
        assert_eq!(former.mode, AttachMode::Observer);
        if server.gate.window == Window::Admitted {
            // The receipt must be in flight before the host mutation, not
            // merely a preliminary check that a new controller can overtake.
            let duplicate = server
                .send(self.second, self.cancel(&replacement.attachment))
                .await;
            rejected(&duplicate, StandardErrorCode::Conflict);
        }
        assert_eq!(
            server.gate.entries(),
            usize::from(server.gate.window == Window::Admitted)
        );
        assert_eq!(server.snapshot(self.job).await?, active);
        server.gate.resume();
        Ok(replacement)
    }

    async fn run(&self) -> Check {
        let server = self.server;
        let active = server.snapshot(self.job).await?;
        assert_eq!(active.state(), State::Active);
        assert_eq!(active.revision(), Revision::new(1));
        let pending = server.send(self.first, self.cancel(&self.old.attachment));
        let (original, replacement) =
            tokio::try_join!(async { Ok(pending.await) }, self.replace(active))?;
        let current = replacement.attachment;
        let receipt = Response::CancellationRequested(self.job.clone());
        match server.gate.window {
            Window::Membership => {
                rejected(&original, StandardErrorCode::Forbidden);
                assert_eq!(server.gate.entries(), 0);
                assert_eq!(server.snapshot(self.job).await?, active);
                // Rejection didn't spend the invocation: the new binding wins it.
                assert_eq!(
                    server.send(self.second, self.cancel(&current)).await,
                    receipt
                );
            }
            Window::Admitted => assert_eq!(original, receipt),
        }
        assert_eq!(server.gate.entries(), 1);
        let settled = server.verify_settlement(self.job).await?;
        let stale = server
            .send(self.first, self.cancel(&self.old.attachment))
            .await;
        rejected(&stale, StandardErrorCode::Forbidden);
        assert_eq!(
            server.send(self.second, self.cancel(&current)).await,
            receipt
        );
        assert_eq!(server.gate.entries(), 1);
        assert_eq!(server.snapshot(self.job).await?, settled);
        Ok(())
    }
}
