//! High-level, presentation-agnostic North client session over RAEP 3.0.

mod io;
mod jobs;
mod lifecycle;
mod ops;
mod transfer;

use crate::catalog::InstanceCatalog;
use crate::clock::ClientClock;
use crate::config::ClientConfig;
use crate::delivery::{ConfirmToken, DeliveryItem, EventDelivery};
use crate::errors::ClientCoreError;
use crate::port::ClientTransport;
use north_domain::{
    Attachment, DiscoverRequest, Domain, FrameId, NorthDomain, Request, ResourceRef,
    ResourceRequest, ResourceResult, Response, StreamPosition,
};
use raep_client::{CancelSafeRead, Carrier, Client, ConnectError, Handshake};
use std::collections::VecDeque;

/// Typed, executor- and presentation-independent North client.
///
/// Wraps a single [`raep_client::Client`] and enforces:
/// - Explicit post-application confirmation via non-`Clone` [`ConfirmToken`].
/// - Bounded buffering of sequenced events racing ahead of correlated replies.
/// - Clean separation between transport, protocol, rejection, codec, and limit errors.
/// - Zero host authority escalation and zero automatic effect resubmission.
pub struct NorthClient<C: Carrier<NorthDomain>, K: ClientClock> {
    pub(crate) inner: Client<NorthDomain, C>,
    pub(crate) clock: K,
    pub(crate) config: ClientConfig,
    pub(crate) early: VecDeque<EventDelivery>,
    pub(crate) early_bytes: usize,
}

impl<C: Carrier<NorthDomain>, K: ClientClock> NorthClient<C, K> {
    /// Opens a carrier through a [`ClientTransport`] and negotiates a RAEP 3.0
    /// connection for `NorthDomain`.
    ///
    /// # Errors
    /// Returns [`ClientCoreError::Connect`] if opening the carrier or
    /// negotiating the session fails, or [`ClientCoreError::DomainIdentity`]
    /// if the domain identity cannot be constructed.
    pub async fn connect_with<T: ClientTransport<Carrier = C> + ?Sized>(
        transport: &T,
        config: ClientConfig,
        clock: K,
    ) -> Result<Self, ClientCoreError<C::Error>> {
        let carrier = transport
            .open()
            .await
            .map_err(|err| ClientCoreError::Connect(ConnectError::Carrier(err)))?;
        Self::connect(carrier, config, clock).await
    }

    /// Negotiates a RAEP 3.0 connection for `NorthDomain`.negotiate
    ///
    /// # Errors
    /// Returns [`ClientCoreError::DomainIdentity`] or [`ClientCoreError::Connect`].
    pub async fn connect(
        carrier: C,
        config: ClientConfig,
        clock: K,
    ) -> Result<Self, ClientCoreError<C::Error>> {
        let offer = north_domain::Negotiate {
            client: config.client_id().clone(),
            domain: NorthDomain::identity().map_err(|_| ClientCoreError::DomainIdentity)?,
            capabilities: config.offers().to_vec(),
        };
        let inner = Client::connect(carrier, offer, config.confirm_window().get())
            .await
            .map_err(ClientCoreError::Connect)?;
        Ok(Self {
            inner,
            clock,
            config,
            early: VecDeque::new(),
            early_bytes: 0,
        })
    }

    /// Negotiated server limits and capabilities for this connection generation.
    #[must_use]
    pub fn handshake(&self) -> &Handshake {
        self.inner.handshake()
    }

    /// Active server-issued attachment binding, if currently attached.
    #[must_use]
    pub fn attachment(&self) -> Option<&Attachment> {
        self.inner.attachment()
    }

    /// Confirmed stream cursor for the active attachment, if any.
    #[must_use]
    pub fn cursor(&self) -> Option<StreamPosition> {
        self.inner.cursor()
    }

    /// Whether the server stopped event delivery without closing the session.
    #[must_use]
    pub fn delivery_interrupted(&self) -> bool {
        self.inner.delivery_interrupted()
    }

    /// Reads the next classified delivery, preferring any buffered early event.
    ///
    /// # Errors
    /// Returns transport, protocol, or confirmation-backpressure errors.
    pub async fn next_delivery(
        &mut self,
    ) -> Result<Option<DeliveryItem>, ClientCoreError<C::Error>> {
        if let Some(early) = self.pop_early() {
            return Ok(Some(DeliveryItem::Event(Box::new(early))));
        }
        self.read_wire().await
    }

    /// Cancellation-safe variant of [`Self::next_delivery`] for carriers
    /// implementing [`CancelSafeRead`].
    ///
    /// # Errors
    /// As for [`Self::next_delivery`].
    pub async fn next_delivery_selectable(
        &mut self,
    ) -> Result<Option<DeliveryItem>, ClientCoreError<C::Error>>
    where
        C: CancelSafeRead<NorthDomain>,
    {
        if let Some(early) = self.pop_early() {
            return Ok(Some(DeliveryItem::Event(Box::new(early))));
        }
        self.read_wire_selectable().await
    }

    /// Pops one already-buffered early event without polling the carrier.
    #[must_use]
    pub fn next_early_delivery(&mut self) -> Option<EventDelivery> {
        self.pop_early()
    }

    /// Marks one delivered event as processed by the consumer.
    ///
    /// # Errors
    /// Returns [`ClientCoreError::ConfirmationOrder`] when the token is not the
    /// oldest unconfirmed delivery, or [`ClientCoreError::Client`] otherwise.
    pub fn confirm(&mut self, token: ConfirmToken) -> Result<(), ClientCoreError<C::Error>> {
        self.inner
            .confirm_processed(&token.into_processed())
            .map_err(|err| match err {
                raep_client::ClientError::ConfirmationGap { .. }
                | raep_client::ClientError::ConfirmationAhead { .. } => {
                    ClientCoreError::ConfirmationOrder
                }
                other => ClientCoreError::Client(other),
            })
    }

    /// Sends the cumulative wire ACK covering all confirmed deliveries.
    ///
    /// # Errors
    /// Returns clock, send, or protocol errors.
    pub async fn acknowledge(&mut self) -> Result<Option<FrameId>, ClientCoreError<C::Error>> {
        let now = self.clock.now_millis()?;
        self.inner
            .acknowledge_confirmed(now)
            .await
            .map_err(ClientCoreError::Send)
    }

    /// Discovers agents, operations, capabilities, and limits visible to the caller.
    ///
    /// # Errors
    /// Returns transport, rejection, or protocol errors.
    pub async fn discover(&mut self) -> Result<InstanceCatalog, ClientCoreError<C::Error>> {
        let id = self.send_req(Request::Discover(DiscoverRequest {})).await?;
        let Response::Discovery(discovery) = self.wait_reply(&id).await? else {
            return Err(ClientCoreError::Protocol("expected discovery response"));
        };
        let handshake = self.inner.handshake();
        Ok(InstanceCatalog::new(
            discovery,
            handshake.welcome.capabilities.clone(),
            handshake.hello.limits.clone(),
        ))
    }

    /// Reads one authorized resource projection on the active session.
    ///
    /// # Errors
    /// Returns [`ClientCoreError::NotAttached`], transport, rejection, or protocol errors.
    pub async fn read_resource(
        &mut self,
        resource: ResourceRef,
    ) -> Result<ResourceResult, ClientCoreError<C::Error>> {
        let attachment = self.require_attachment()?.attachment.clone();
        let id = self
            .send_req(Request::Resource(ResourceRequest {
                attachment,
                resource,
            }))
            .await?;
        let Response::Resource(result) = self.wait_reply(&id).await? else {
            return Err(ClientCoreError::Protocol("expected resource response"));
        };
        Ok(result)
    }
}
