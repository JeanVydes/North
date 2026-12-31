//! The client transport as a platform-neutral port a host implements.
//!
//! Mirrors Norte's `norte-http::HttpTransport` boundary: [`crate::NorthClient`]
//! never names a runtime, socket, or browser API, and the transport never names
//! a presentation layer. Built-in target-gated implementations live in
//! [`crate::transports`]; WASI, edge, mobile, desktop, and test hosts can
//! implement [`ClientTransport`] directly.

use north_domain::NorthDomain;
use raep_client::Carrier;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// Boxed `Send` future returned by [`ClientTransport::open`].
///
/// Always `Send`: a browser transport keeps its JavaScript objects on a
/// `spawn_local` task and returns a carrier holding only channel ends, so
/// [`crate::NorthClient`] futures remain `Send` on every target.
pub type TransportFuture<'a, C> =
    Pin<Box<dyn Future<Output = Result<C, <C as Carrier<NorthDomain>>::Error>> + Send + 'a>>;

/// Opens a fresh RAEP 3.0 carrier for `NorthDomain`.
///
/// Implementations own destination validation, credential handling, TLS/origin
/// checks, and platform I/O. Calling [`Self::open`] again produces an
/// independent carrier generation for [`crate::NorthClient::reconnect_with`]
/// without leaking transport state into the client core.
pub trait ClientTransport: Send + Sync {
    /// Concrete carrier produced for each connection generation.
    type Carrier: Carrier<NorthDomain> + Send;

    /// Opens a single RAEP 3.0 carrier ready for negotiation.
    ///
    /// # Errors
    /// Returns the carrier's transport error if configuration, handshake, TLS,
    /// subprotocol validation, or connect deadline fails.
    fn open(&self) -> TransportFuture<'_, Self::Carrier>;
}

impl<T: ClientTransport + ?Sized> ClientTransport for &T {
    type Carrier = T::Carrier;

    fn open(&self) -> TransportFuture<'_, Self::Carrier> {
        (**self).open()
    }
}

impl<T: ClientTransport + ?Sized> ClientTransport for Box<T> {
    type Carrier = T::Carrier;

    fn open(&self) -> TransportFuture<'_, Self::Carrier> {
        (**self).open()
    }
}

impl<T: ClientTransport + ?Sized> ClientTransport for Arc<T> {
    type Carrier = T::Carrier;

    fn open(&self) -> TransportFuture<'_, Self::Carrier> {
        (**self).open()
    }
}
