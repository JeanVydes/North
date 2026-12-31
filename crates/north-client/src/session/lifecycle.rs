//! Session creation, attachment, detachment, closure, reconnect, and recovery.

use super::NorthClient;
use crate::clock::ClientClock;
use crate::errors::ClientCoreError;
use crate::port::ClientTransport;
use north_domain::{
    AttachAccess, AttachRequest, Attachment, AttachmentId, CloseRequest, DetachRequest, FrameId,
    InvocationId, NorthDomain, NorthSessionTarget, Request, Response, SessionId, SessionTarget,
    StreamPosition,
};
use raep_client::{Carrier, ConnectError, ReconnectError, Unanswered};

impl<C: Carrier<NorthDomain>, K: ClientClock> NorthClient<C, K> {
    /// Creates a new session and acquires controller authority.
    ///
    /// # Errors
    /// Returns transport, rejection, or protocol errors.
    pub async fn create_session(
        &mut self,
        target: NorthSessionTarget,
    ) -> Result<Attachment, ClientCoreError<C::Error>> {
        self.create_session_with_invocation(target, InvocationId::generate())
            .await
    }

    /// Creates a new session using an explicit idempotent invocation identifier.
    ///
    /// # Errors
    /// Returns transport, rejection, or protocol errors.
    pub async fn create_session_with_invocation(
        &mut self,
        target: NorthSessionTarget,
        invocation: InvocationId,
    ) -> Result<Attachment, ClientCoreError<C::Error>> {
        if self.inner.attachment().is_none() {
            self.early.clear();
            self.early_bytes = 0;
        }
        let id = self
            .send_req(Request::Attach(AttachRequest {
                target: SessionTarget::Create(target),
                access: AttachAccess::AcquireController,
                invocation,
                after: None,
            }))
            .await?;
        let Response::Attached(binding) = self.wait_reply(&id).await? else {
            return Err(ClientCoreError::Protocol("expected attached response"));
        };
        Ok(binding)
    }

    /// Attaches to an existing session with explicit access and optional replay cursor.
    ///
    /// # Errors
    /// Returns transport, rejection, or protocol errors.
    pub async fn attach_session(
        &mut self,
        session: SessionId,
        access: AttachAccess,
        after: Option<StreamPosition>,
    ) -> Result<Attachment, ClientCoreError<C::Error>> {
        self.attach_session_with_invocation(session, access, after, InvocationId::generate())
            .await
    }

    /// Attaches to an existing session with an explicit invocation identifier.
    ///
    /// # Errors
    /// Returns transport, rejection, or protocol errors.
    pub async fn attach_session_with_invocation(
        &mut self,
        session: SessionId,
        access: AttachAccess,
        after: Option<StreamPosition>,
        invocation: InvocationId,
    ) -> Result<Attachment, ClientCoreError<C::Error>> {
        if self.inner.attachment().is_none() {
            self.early.clear();
            self.early_bytes = 0;
        }
        let id = self
            .send_req(Request::Attach(AttachRequest {
                target: SessionTarget::Existing(session),
                access,
                invocation,
                after,
            }))
            .await?;
        let Response::Attached(binding) = self.wait_reply(&id).await? else {
            return Err(ClientCoreError::Protocol("expected attached response"));
        };
        Ok(binding)
    }

    /// Detaches the active attachment without closing the underlying session.
    ///
    /// # Errors
    /// Returns [`ClientCoreError::NotAttached`], transport, rejection, or protocol errors.
    pub async fn detach(&mut self) -> Result<AttachmentId, ClientCoreError<C::Error>> {
        let attachment = self.require_attachment()?.attachment.clone();
        let id = self
            .send_req(Request::Detach(DetachRequest { attachment }))
            .await?;
        let Response::Detached(detached) = self.wait_reply(&id).await? else {
            return Err(ClientCoreError::Protocol("expected detached response"));
        };
        self.early.clear();
        self.early_bytes = 0;
        Ok(detached)
    }

    /// Requests closure of the active session.
    ///
    /// # Errors
    /// Returns [`ClientCoreError::NotAttached`], transport, rejection, or protocol errors.
    pub async fn close_session(&mut self) -> Result<SessionId, ClientCoreError<C::Error>> {
        let attachment = self.require_attachment()?.attachment.clone();
        let id = self
            .send_req(Request::Close(CloseRequest {
                attachment,
                invocation: InvocationId::generate(),
            }))
            .await?;
        let Response::Closed(closed) = self.wait_reply(&id).await? else {
            return Err(ClientCoreError::Protocol("expected closed response"));
        };
        Ok(closed)
    }

    /// Opens a replacement carrier through a [`ClientTransport`] and requests
    /// reattachment at the last confirmed cursor. Never resubmits ambiguous
    /// effects automatically.
    ///
    /// # Errors
    /// Returns [`ClientCoreError::Reconnect`] if opening the carrier or
    /// reconnecting fails, or clock/protocol errors.
    pub async fn reconnect_with<T: ClientTransport<Carrier = C> + ?Sized>(
        &mut self,
        transport: &T,
        session: SessionId,
        access: AttachAccess,
    ) -> Result<Attachment, ClientCoreError<C::Error>> {
        let carrier = transport.open().await.map_err(|err| {
            ClientCoreError::Reconnect(ReconnectError::Connect(ConnectError::Carrier(err)))
        })?;
        self.reconnect(carrier, session, access).await
    }

    /// Replaces the underlying carrier and requests reattachment at the last
    /// confirmed cursor. Never resubmits ambiguous effects automatically.
    ///
    /// # Errors
    /// Returns clock or reconnect errors.
    pub async fn reconnect(
        &mut self,
        carrier: C,
        session: SessionId,
        access: AttachAccess,
    ) -> Result<Attachment, ClientCoreError<C::Error>> {
        let now = self.clock.now_millis()?;
        let request = AttachRequest {
            target: SessionTarget::Existing(session),
            access,
            invocation: InvocationId::generate(),
            after: None,
        };
        let id = self
            .inner
            .reconnect(carrier, request, now)
            .await
            .map_err(ClientCoreError::Reconnect)?;
        self.early.clear();
        self.early_bytes = 0;
        let Response::Attached(binding) = self.wait_reply(&id).await? else {
            return Err(ClientCoreError::Protocol("expected attached response"));
        };
        Ok(binding)
    }

    /// Drains requests whose outcomes remain unknown after disconnect or reconnect.
    #[must_use]
    pub fn take_unresolved_requests(&mut self) -> Vec<Unanswered<NorthDomain>> {
        self.inner.take_unresolved_requests()
    }

    /// Explicitly retries a proven idempotent extension invocation after rediscovery.
    ///
    /// # Errors
    /// Returns clock or send errors; non-idempotent requests are rejected by RAEP.
    pub async fn recover_invocation(
        &mut self,
        original: &Unanswered<NorthDomain>,
    ) -> Result<FrameId, ClientCoreError<C::Error>> {
        let now = self.clock.now_millis()?;
        self.inner
            .recover_invocation(original, now)
            .await
            .map_err(ClientCoreError::Send)
    }

    /// Shuts down the underlying carrier cleanly. Calling again is safe.
    ///
    /// # Errors
    /// Returns [`ClientCoreError::Shutdown`] if the carrier fails to close.
    pub async fn shutdown(&mut self) -> Result<(), ClientCoreError<C::Error>> {
        self.inner
            .shutdown()
            .await
            .map_err(ClientCoreError::Shutdown)
    }
}
