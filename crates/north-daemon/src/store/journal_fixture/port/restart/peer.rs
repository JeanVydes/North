//! A clean protocol peer observes from origin. The restarted server never
//! receives a dispatch path even if a regression surfaces a pending Submit.
use super::{Boot, Check, FixturePort, check_store, lease, now};
use raep_ports::{
    Authorizer, DurableSessionJournal, DurableStorageError, ExecutionControl, InvocationContext,
    RuntimeError, RuntimeFuture,
};
use raep_server::{ConnectionContext, ProtocolServer};
use raep_types::{
    AgentId, AttachAccess, AttachMode, AttachRequest, Attachment, Content, ContentPart, Envelope,
    ErrorCode, Event, ExecutionId, FrameId, InvocationId, Message, MessageId, Request, Response,
    SessionId, SessionTarget, StandardErrorCode, SubmitRequest,
};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
pub(super) struct NoDispatch(pub(super) AtomicUsize);

impl NoDispatch {
    fn reject<T>(&self) -> RuntimeFuture<'_, T> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Err(RuntimeError::OutcomeUnknown {
                message: "restart has no authority to dispatch".into(),
            })
        })
    }
}

impl ExecutionControl for NoDispatch {
    fn submit<'a>(
        &'a self,
        _: &'a InvocationContext,
        _: &'a SessionId,
        _: Message,
    ) -> RuntimeFuture<'a, ExecutionId> {
        self.reject()
    }

    fn cancel<'a>(&'a self, _: &'a InvocationContext, _: &'a ExecutionId) -> RuntimeFuture<'a, ()> {
        self.reject()
    }
}

pub(in crate::store::journal_fixture::port) struct Peer<'a, A> {
    pub(in crate::store::journal_fixture::port) server: &'a ProtocolServer,
    pub(in crate::store::journal_fixture::port) connection: &'a ConnectionContext,
    pub(in crate::store::journal_fixture::port) access: &'a A,
}

impl<A: Authorizer + Sync> Peer<'_, A> {
    pub(in crate::store::journal_fixture::port) async fn send(
        &self,
        request: Request,
    ) -> Check<Response> {
        let id = FrameId::generate();
        let frame = Envelope::new(id.clone(), now()?, (), request);
        let result = self
            .server
            .dispatch(self.connection, frame, self.access, now()?)
            .await;
        assert_eq!(result.header.metadata.request, id);
        Ok(result.message)
    }

    pub(in crate::store::journal_fixture::port) async fn attach(
        &self,
        target: SessionTarget,
        access: AttachAccess,
    ) -> Check<Response> {
        self.send(Request::Attach(AttachRequest {
            target,
            access,
            after: None,
            invocation: InvocationId::generate(),
        }))
        .await
    }

    async fn create(&self) -> Check<(Attachment, ExecutionId)> {
        let target = SessionTarget::Create(AgentId::new("north")?);
        let Response::Attached(binding) =
            self.attach(target, AttachAccess::AcquireController).await?
        else {
            return Err("controller attach rejected".into());
        };
        assert_eq!(binding.mode, AttachMode::Controller);
        let request = Request::Submit(SubmitRequest {
            attachment: binding.attachment.clone(),
            invocation: InvocationId::generate(),
            message: Message {
                id: MessageId::generate(),
                content: Content::new(vec![ContentPart::Text("stream".into())])?,
            },
        });
        let Response::Accepted(job) = self.send(request).await? else {
            return Err("submit was not accepted".into());
        };
        Ok((binding, job.execution))
    }

    async fn observe(&self, port: &FixturePort, session: &SessionId) -> Check<(Attachment, u64)> {
        let (previous, expiry) = lease(port, session).await?;
        // Prove the unexpired generation is held, not just that Attach failed.
        assert_eq!(
            port.acquire(session.as_str(), "contender", 1000).await,
            Err(DurableStorageError::LeaseHeld)
        );
        let target = || SessionTarget::Existing(session.clone());
        let Response::Rejected(error) = self.attach(target(), AttachAccess::Observe).await? else {
            return Err("live foreign lease bypassed".into());
        };
        assert_eq!(
            error.code,
            ErrorCode::Standard(StandardErrorCode::BackendFailure)
        );
        assert_eq!(lease(port, session).await?.0, previous);
        port.work(move |journal| journal.advance_to(expiry)).await?;
        let Response::Attached(binding) = self.attach(target(), AttachAccess::Observe).await?
        else {
            return Err("observer could not reopen expired lease".into());
        };
        assert_eq!(binding.mode, AttachMode::Observer);
        assert_eq!(&binding.session, session);
        assert_eq!(binding.high_water.map(std::num::NonZeroU64::get), Some(7));
        Ok((binding, previous))
    }

    pub(super) async fn read(
        &self,
        boot: &Boot,
        port: &FixturePort,
    ) -> Check<Vec<Envelope<Event>>> {
        let (binding, job, old_token) = match boot {
            Boot::Original => {
                let (binding, id) = self.create().await?;
                (binding, Some(id), None)
            }
            Boot::Observe(session) => {
                let (binding, token) = self.observe(port, session).await?;
                (binding, None, Some(token))
            }
        };
        let mut result = Vec::new();
        for sequence in 1..=7 {
            let mut events = self
                .server
                .next_events(self.connection, &binding.attachment, self.access, 1)
                .await
                .map_err(|e| format!("event unavailable: {:?}", e.code))?;
            assert_eq!(events.len(), 1);
            let envelope = events.pop().ok_or("missing event")?;
            let meta = &envelope.header.metadata;
            assert_eq!(meta.session, binding.session);
            assert_eq!(meta.position.stream, binding.stream);
            assert_eq!(meta.position.sequence.get(), sequence);
            if let Some(id) = &job {
                assert_eq!(envelope.message.execution(), Some(id));
            }
            assert_eq!(envelope.message.is_terminal(), sequence == 7);
            self.server
                .record_emitted(self.connection, &binding.attachment, &meta.position)
                .map_err(|_| "invalid emitted cursor")?;
            result.push(envelope);
        }
        check_store(port, &binding.session, old_token, &result).await?;
        Ok(result)
    }
}
