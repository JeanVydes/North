//! Typed error taxonomy separating transport, protocol, rejection, codec, and local limits.

use crate::clock::ClockError;
use north_domain::{ErrorCode, ProtocolError, ReplayGap, StandardErrorCode};
use raep_client::{ClientError, ConnectError, NextError, ReconnectError, SendError, ShutdownError};
use std::fmt;

/// Structured host rejection preserving the exact wire code and optional replay gap.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("request rejected ({code:?}): {message}")]
pub struct ProtocolRejection {
    /// Exact standard or extension error code from the server.
    pub code: ErrorCode,
    /// Server-provided safe diagnostic message.
    pub message: String,
    /// Explicit replay bounds when `code` is `ReplayUnavailable`.
    pub replay_gap: Option<ReplayGap>,
}

impl From<ProtocolError> for ProtocolRejection {
    fn from(error: ProtocolError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            replay_gap: error.replay_gap,
        }
    }
}

impl ProtocolRejection {
    /// Standard error code when the rejection is not extension-defined.
    #[must_use]
    pub fn standard_code(&self) -> Option<StandardErrorCode> {
        match &self.code {
            ErrorCode::Standard(code) => Some(code.clone()),
            ErrorCode::Extension(_) => None,
        }
    }
}

/// Top-level error returned by [`crate::NorthClient`] operations.
///
/// Transport errors, protocol violations, server rejections, clock errors,
/// codec mismatches, and local bounds remain distinct so consumers never
/// confuse a failed send with a rejected request or a missing execution.
#[derive(Debug, thiserror::Error)]
pub enum ClientCoreError<E: std::error::Error + 'static> {
    /// Initial negotiation failed.
    #[error("connection negotiation failed")]
    Connect(#[source] ConnectError<E>),
    /// Outbound frame transmission failed; do not assume non-execution.
    #[error("send failed; do not assume non-execution")]
    Send(#[source] SendError<E>),
    /// Inbound delivery or carrier read failed; no automatic resubmission.
    #[error("receive failed; no automatic resubmission")]
    Receive(#[source] NextError<E>),
    /// Reconnection onto a replacement carrier failed.
    #[error("reconnect failed")]
    Reconnect(#[source] ReconnectError<E>),
    /// Carrier shutdown failed; calling shutdown again is safe.
    #[error("shutdown failed")]
    Shutdown(#[source] ShutdownError<E>),
    /// Local RAEP client state invariant or backpressure violation.
    #[error("client protocol state error")]
    Client(#[from] ClientError),
    /// The injected wall clock could not produce a valid timestamp.
    #[error(transparent)]
    Clock(#[from] ClockError),
    /// The server explicitly rejected a correlated request.
    #[error(transparent)]
    Rejected(#[from] ProtocolRejection),
    /// The peer returned an unexpected frame or inconsistent binding.
    #[error("unexpected protocol frame or binding: {0}")]
    Protocol(&'static str),
    /// The peer closed the carrier cleanly before the expected reply or event.
    #[error("transport closed before completion")]
    EndOfStream,
    /// Domain identity construction failed.
    #[error("invalid north domain identity")]
    DomainIdentity,
    /// A requested local bound (early events, bytes, or scan count) was exceeded.
    #[error("client bound exceeded: {0}")]
    Limit(&'static str),
    /// A raw JSON input failed validation or a typed payload failed serialization/decoding.
    #[error("payload codec error: {0}")]
    Codec(&'static str),
    /// An operation lookup failed (absent or ambiguous contract) or resource kind mismatched.
    #[error("operation unavailable or incompatible with target resource")]
    Operation,
    /// The requested binding alias could not be encoded for the submission.
    #[error("invalid binding selection extension payload")]
    BindingSelection,
    /// The client currently has no active session attachment.
    #[error("no active session attachment")]
    NotAttached,
    /// The caller attempted to confirm a token that is not the oldest pending delivery.
    #[error("confirmation token does not match the oldest unconfirmed delivery")]
    ConfirmationOrder,
}

impl<E: std::error::Error + 'static> ClientCoreError<E> {
    /// Whether this error represents local confirmation backpressure that keeps
    /// the connection usable once pending deliveries are confirmed.
    #[must_use]
    pub fn is_confirmation_backpressure(&self) -> bool {
        matches!(
            self,
            Self::Receive(NextError::Client(ClientError::ConfirmationBackpressure))
                | Self::Client(ClientError::ConfirmationBackpressure)
        )
    }

    /// Maps the underlying transport error type without losing protocol details.
    pub fn map_carrier<T: std::error::Error + 'static>(
        self,
        map: impl FnOnce(E) -> T,
    ) -> ClientCoreError<T>
    where
        E: fmt::Debug,
    {
        match self {
            Self::Connect(ConnectError::Carrier(err)) => {
                ClientCoreError::Connect(ConnectError::Carrier(map(err)))
            }
            Self::Connect(ConnectError::Client(err)) => {
                ClientCoreError::Connect(ConnectError::Client(err))
            }
            Self::Connect(ConnectError::DomainMismatch) => {
                ClientCoreError::Connect(ConnectError::DomainMismatch)
            }
            Self::Connect(ConnectError::Negotiation) => {
                ClientCoreError::Connect(ConnectError::Negotiation)
            }
            Self::Send(SendError::Carrier(err)) => {
                ClientCoreError::Send(SendError::Carrier(map(err)))
            }
            Self::Send(SendError::Client(err)) => ClientCoreError::Send(SendError::Client(err)),
            Self::Receive(NextError::Carrier(err)) => {
                ClientCoreError::Receive(NextError::Carrier(map(err)))
            }
            Self::Receive(NextError::Client(err)) => {
                ClientCoreError::Receive(NextError::Client(err))
            }
            Self::Reconnect(ReconnectError::Connect(ConnectError::Carrier(err))) => {
                ClientCoreError::Reconnect(ReconnectError::Connect(ConnectError::Carrier(map(err))))
            }
            Self::Reconnect(ReconnectError::PreviousCarrier(err)) => {
                ClientCoreError::Reconnect(ReconnectError::PreviousCarrier(map(err)))
            }
            Self::Reconnect(ReconnectError::Send(SendError::Carrier(err))) => {
                ClientCoreError::Reconnect(ReconnectError::Send(SendError::Carrier(map(err))))
            }
            Self::Reconnect(ReconnectError::Client(err)) => {
                ClientCoreError::Reconnect(ReconnectError::Client(err))
            }
            Self::Reconnect(ReconnectError::Send(SendError::Client(err))) => {
                ClientCoreError::Reconnect(ReconnectError::Send(SendError::Client(err)))
            }
            Self::Reconnect(ReconnectError::Connect(ConnectError::Client(err))) => {
                ClientCoreError::Reconnect(ReconnectError::Connect(ConnectError::Client(err)))
            }
            Self::Reconnect(ReconnectError::Connect(ConnectError::DomainMismatch)) => {
                ClientCoreError::Reconnect(ReconnectError::Connect(ConnectError::DomainMismatch))
            }
            Self::Reconnect(ReconnectError::Connect(ConnectError::Negotiation)) => {
                ClientCoreError::Reconnect(ReconnectError::Connect(ConnectError::Negotiation))
            }
            Self::Shutdown(ShutdownError::Carrier(err)) => {
                ClientCoreError::Shutdown(ShutdownError::Carrier(map(err)))
            }
            Self::Client(err) => ClientCoreError::Client(err),
            Self::Clock(err) => ClientCoreError::Clock(err),
            Self::Rejected(err) => ClientCoreError::Rejected(err),
            Self::Protocol(msg) => ClientCoreError::Protocol(msg),
            Self::EndOfStream => ClientCoreError::EndOfStream,
            Self::DomainIdentity => ClientCoreError::DomainIdentity,
            Self::Limit(msg) => ClientCoreError::Limit(msg),
            Self::Codec(msg) => ClientCoreError::Codec(msg),
            Self::Operation => ClientCoreError::Operation,
            Self::BindingSelection => ClientCoreError::BindingSelection,
            Self::NotAttached => ClientCoreError::NotAttached,
            Self::ConfirmationOrder => ClientCoreError::ConfirmationOrder,
        }
    }
}

/// Failure while validating a bounded raw JSON operation payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RawInputError {
    /// The input payload was empty or whitespace-only.
    #[error("raw invocation input is empty")]
    Empty,
    /// The input payload exceeded the configured byte limit.
    #[error("raw invocation input exceeds limit")]
    TooLarge,
}

impl<E: std::error::Error + 'static> From<RawInputError> for ClientCoreError<E> {
    fn from(error: RawInputError) -> Self {
        match error {
            RawInputError::Empty => Self::Codec("raw invocation input is empty"),
            RawInputError::TooLarge => Self::Limit("raw invocation input exceeds limit"),
        }
    }
}

/// Failure while folding ordered North message events into a native [`north_domain::Message`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AssemblyError {
    /// The event belongs to another session or stream.
    #[error("wrong message stream")]
    Stream,
    /// A gap requires replay or rebuild before applying more output.
    #[error("message assembly requires contiguous replay or rebuild")]
    Gap,
    /// The event contradicts the open-message lifecycle.
    #[error("invalid message lifecycle")]
    Lifecycle,
    /// The identity or byte bound would be exceeded.
    #[error("message assembly capacity exhausted")]
    Capacity,
}

/// Failure while updating the bounded client-side [`crate::ExecutionTracker`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TrackerError {
    /// An execution or interaction capacity bound was exceeded.
    #[error("execution tracker capacity exhausted: {0}")]
    Capacity(&'static str),
}
