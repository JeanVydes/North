//! Connection, attachment, and strict delivery/ack handling over a single `NorthClient`.

use crate::repl::state::ReplState;
use north_client::{
    ClientConfig, ClientCoreError, DeliveryItem, DeliveryRecovery, NorthClient, SystemClock,
    transports::native::NativeTransport,
};
use north_domain::{
    AdvertisedCapability, AgentWorkspaceScope, ContractVersion, ErrorCode, ExtensionName,
    InvocationId, InvocationOutcome, NorthDomain, NorthSessionTarget, OperationContractId,
    ResourceRef, SessionId, StandardCapability, StandardErrorCode,
};
use raep_net::{NetworkCarrier, NetworkError};
use serde::{Serialize, de::DeserializeOwned};
use std::str::FromStr;
use thiserror::Error;

/// Single-owner REPL RAEP client wrapper.
pub struct ReplClient {
    pub(super) inner: NorthClient<NetworkCarrier<NorthDomain>, SystemClock>,
    pub(super) session: SessionId,
    pub(super) use_loop_query: bool,
}

/// Errors surfaced by [`ReplClient`].
#[derive(Debug, Error)]
pub enum ReplClientError {
    /// Endpoint or bearer configuration error.
    #[error("endpoint configuration failed: {0}")]
    Endpoint(#[from] NetworkError),
    /// Server denied session or operation authority.
    #[error("authority denied: {0}")]
    Denied(String),
    /// Server rejected the request because the operation or target was not found.
    #[error("target not found: {0}")]
    NotFound(String),
    /// RAEP client-core failure.
    #[error("client error: {0}")]
    Client(String),
    /// Operation returned an unexpected asynchronous handle instead of payload.
    #[error("operation '{0}' returned unexpected async handle")]
    UnexpectedAsync(&'static str),
    /// Invalid contract or session identifier.
    #[error("invalid identifier: {0}")]
    InvalidId(String),
    /// Local file I/O error (for attachments).
    #[error("attachment I/O failed: {0}")]
    Io(#[from] std::io::Error),
}

impl From<ClientCoreError<NetworkError>> for ReplClientError {
    fn from(value: ClientCoreError<NetworkError>) -> Self {
        match value {
            ClientCoreError::Rejected(rej)
                if matches!(
                    rej.code,
                    ErrorCode::Standard(
                        StandardErrorCode::Forbidden | StandardErrorCode::Unauthorized
                    )
                ) =>
            {
                Self::Denied(format!("{:?}: {}", rej.code, rej.message))
            }
            ClientCoreError::Rejected(rej)
                if matches!(rej.code, ErrorCode::Standard(StandardErrorCode::NotFound)) =>
            {
                Self::NotFound(format!("{:?}: {}", rej.code, rej.message))
            }
            other => Self::Client(other.to_string()),
        }
    }
}

/// Connects to `url` with `bearer` over WebSocket, offering `ContentTransfer`,
/// and attaches to `existing_session` or a new
/// `AgentWorkspace(AllAuthorized)` session.
///
/// # Errors
/// Returns [`ReplClientError::Denied`] when the host rejects `AgentWorkspace`
/// or authentication; never fabricates a fallback session.
pub async fn connect_and_attach(
    url: &str,
    bearer: &str,
    existing_session: Option<&str>,
) -> Result<ReplClient, ReplClientError> {
    let transport = NativeTransport::websocket(url, bearer)?;
    let config = ClientConfig::default().offer(AdvertisedCapability::Known(
        StandardCapability::ContentTransfer,
    ));
    let mut inner = NorthClient::connect_with(&transport, config, SystemClock).await?;
    let attachment = match existing_session {
        Some(raw) => {
            let sid =
                SessionId::from_str(raw).map_err(|_| ReplClientError::InvalidId(raw.to_owned()))?;
            inner
                .attach_session(sid, north_domain::AttachAccess::AcquireController, None)
                .await?
        }
        None => {
            inner
                .create_session(NorthSessionTarget::AgentWorkspace(
                    AgentWorkspaceScope::AllAuthorized,
                ))
                .await?
        }
    };
    Ok(ReplClient {
        session: attachment.session,
        inner,
        use_loop_query: true,
    })
}

impl ReplClient {
    /// Active RAEP session identifier.
    #[must_use]
    pub fn session_id(&self) -> &str {
        self.session.as_str()
    }

    /// Invokes a synchronous session-scoped operation and decodes its returned DTO.
    ///
    /// If local confirmation backpressure blocks the call, drains already-buffered
    /// early deliveries (confirming and acknowledging them) and retries once.
    pub(super) async fn invoke_sync<I: Serialize, O: DeserializeOwned>(
        &mut self,
        name: &'static str,
        version: &'static str,
        input: I,
    ) -> Result<O, ReplClientError> {
        let contract = OperationContractId {
            name: ExtensionName::new(name)
                .map_err(|_| ReplClientError::InvalidId(name.to_owned()))?,
            version: ContractVersion::new(version)
                .map_err(|_| ReplClientError::InvalidId(version.to_owned()))?,
        };
        let invocation = InvocationId::generate();
        let resource = ResourceRef::Session(self.session.clone());
        let outcome = match self
            .inner
            .invoke_typed::<&I, O>(north_client::TypedInvocation {
                invocation: invocation.clone(),
                contract: contract.clone(),
                resource: resource.clone(),
                input: &input,
            })
            .await
        {
            Ok(out) => out,
            Err(err) if err.is_confirmation_backpressure() => {
                if !self.drain_early_deliveries(None).await {
                    return Err(err.into());
                }
                self.inner
                    .invoke_typed::<&I, O>(north_client::TypedInvocation {
                        invocation,
                        contract,
                        resource,
                        input: &input,
                    })
                    .await?
            }
            Err(err) => return Err(err.into()),
        };
        match outcome {
            InvocationOutcome::Returned(out) => Ok(out),
            InvocationOutcome::Started(_) => Err(ReplClientError::UnexpectedAsync(name)),
        }
    }

    /// Drains already-buffered early RAEP deliveries (never touches idle transport I/O),
    /// confirms each in order, and sends one batched acknowledgement when non-empty.
    pub async fn drain_buffered_events(&mut self, state: &mut ReplState) -> bool {
        self.drain_early_deliveries(Some(state)).await
    }

    async fn drain_early_deliveries(&mut self, mut state: Option<&mut ReplState>) -> bool {
        let mut drained = false;
        while let Some(delivery) = self.inner.next_early_delivery() {
            if matches!(delivery.envelope.message, north_domain::Event::Withheld(_))
                && let Some(st) = state.as_deref_mut()
            {
                st.activity_line = Some("server event withheld".to_owned());
            }
            if let Err(err) = self.inner.confirm(delivery.confirm) {
                if let Some(st) = state.as_deref_mut() {
                    st.set_toast(format!("event confirm failed: {err}"));
                }
                break;
            }
            drained = true;
        }
        if drained
            && let Err(err) = self.inner.acknowledge().await
            && let Some(st) = state
        {
            st.set_toast(format!("event acknowledge failed: {err}"));
        }
        drained
    }

    /// Drains one pending RAEP delivery enforcing apply -> `confirm` -> `acknowledge`.
    /// Cancel-safe for use inside `tokio::select!`.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] if reading, confirming, or acknowledging fails.
    pub async fn drain_next_event(
        &mut self,
        state: &mut ReplState,
    ) -> Result<bool, ReplClientError> {
        let Some(item) = self.inner.next_delivery_selectable().await? else {
            return Ok(false);
        };
        match item {
            DeliveryItem::Event(delivery) => {
                if matches!(delivery.envelope.message, north_domain::Event::Withheld(_)) {
                    state.activity_line = Some("server event withheld".to_owned());
                }
                self.inner.confirm(delivery.confirm)?;
                let _ = self.inner.acknowledge().await;
                Ok(true)
            }
            DeliveryItem::Recovery(
                DeliveryRecovery::Gap { .. }
                | DeliveryRecovery::ReplayExpired { .. }
                | DeliveryRecovery::Interrupted,
            ) => {
                state.set_toast("event stream recovery required; refresh state");
                Ok(true)
            }
            DeliveryItem::Response { .. } | DeliveryItem::Control(_) => Ok(false),
        }
    }

    /// Cleanly detaches and closes the transport connection.
    pub async fn shutdown(mut self) {
        let _ = self.inner.shutdown().await;
    }
}
