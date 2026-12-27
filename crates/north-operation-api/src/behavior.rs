//! Typed host behavior admission for operation sources.
//!
//! The host binds each admitted behavior to its runtime execution lifecycle.
//! The extension supplies cooperative work and a cancellation token; it never
//! receives a supervisor, a parent scope or a raw execution identity.

mod retention;
pub use retention::{RetainedCodec, RetentionSpec};

use crate::{InvocationContext, ResourceRef};
use raep_ports::{BoxFuture, RuntimeError};
use raep_types::{InvocationId, Principal};
use std::any::Any;
use std::future::Future;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Owned, content-free projection of one authorized invocation.
#[derive(Clone, Debug)]
pub struct InvocationView {
    principal: Principal,
    resource: ResourceRef,
    invocation: InvocationId,
    fingerprint: [u8; 32],
}

impl InvocationView {
    /// Host-only construction from an admitted invocation context.
    #[doc(hidden)]
    #[must_use]
    pub fn new(
        principal: Principal,
        resource: ResourceRef,
        invocation: InvocationId,
        fingerprint: [u8; 32],
    ) -> Self {
        Self {
            principal,
            resource,
            invocation,
            fingerprint,
        }
    }

    /// Projects the authenticated RAEP invocation without exposing mutable state.
    #[doc(hidden)]
    #[must_use]
    pub fn from_context(context: &InvocationContext) -> Self {
        Self::new(
            context.principal().clone(),
            context.key().resource().clone(),
            context.invocation().clone(),
            *context.fingerprint().as_bytes(),
        )
    }

    /// Authenticated principal of the invocation.
    #[must_use]
    pub fn principal(&self) -> &Principal {
        &self.principal
    }

    /// Authorized resource of the invocation.
    #[must_use]
    pub fn resource(&self) -> &ResourceRef {
        &self.resource
    }

    /// Caller correlation identity.
    #[must_use]
    pub fn invocation(&self) -> &InvocationId {
        &self.invocation
    }

    /// Canonical commitment to the request semantics.
    #[must_use]
    pub fn fingerprint(&self) -> &[u8; 32] {
        &self.fingerprint
    }
}

/// Settled value erased only between the typed API and host admission.
type Admitted = Box<dyn Any + Send>;

/// Host-owned admission of one operation behavior under the runtime lifecycle.
///
/// Implementations live in the trusted composition root. An extension never
/// implements or names this trait; it only receives the resulting
/// [`Behavior`].
pub trait Admission: Send + Sync {
    /// Admits and runs one behavior, returning its settled value.
    ///
    /// Cancellation is cooperative: the implementation cancels the supplied
    /// token when the admitted execution stops and always settles the
    /// returned future.
    fn admit(
        &self,
        invocation: InvocationView,
        cancellation: CancellationToken,
        work: BoxFuture<'static, Admitted>,
    ) -> BoxFuture<'static, Result<Admitted, RuntimeError>>;
    /// Admit work with a bounded, host-owned retained result.
    fn admit_retained(
        &self,
        _invocation: InvocationView,
        _contract: crate::OperationContractId,
        _policy: RetentionSpec,
        _codec: RetainedCodec,
        _cancellation: CancellationToken,
        _work: BoxFuture<'static, Admitted>,
    ) -> BoxFuture<'static, Result<Vec<u8>, RuntimeError>> {
        Box::pin(async { Err(RuntimeError::Unsupported) })
    }
    /// Read an existing retained result without admitting work.
    fn read_retained(
        &self,
        _invocation: InvocationView,
        _contract: crate::OperationContractId,
        _policy: RetentionSpec,
    ) -> BoxFuture<'static, Result<Vec<u8>, RuntimeError>> {
        Box::pin(async { Err(RuntimeError::Unsupported) })
    }
}

/// Admission capability received by an operation source.
#[derive(Clone)]
pub struct Behavior {
    admission: Arc<dyn Admission>,
}

impl Behavior {
    /// Host-only construction from the runtime admission implementation.
    #[doc(hidden)]
    #[must_use]
    pub fn new(admission: Arc<dyn Admission>) -> Self {
        Self { admission }
    }

    /// Runs `work` as one admitted behavior with a real execution identity.
    ///
    /// # Errors
    /// Returns the host's typed admission or settlement failure, or a
    /// mismatch between the admitted value and `R`.
    pub async fn admit<F, R>(
        &self,
        context: &InvocationContext,
        cancellation: CancellationToken,
        work: F,
    ) -> Result<R, RuntimeError>
    where
        F: Future<Output = R> + Send + 'static,
        R: Send + 'static,
    {
        let invocation = InvocationView::new(
            context.principal().clone(),
            context.key().resource().clone(),
            context.invocation().clone(),
            *context.fingerprint().as_bytes(),
        );
        let work: BoxFuture<'static, Admitted> =
            Box::pin(async move { Box::new(work.await) as Admitted });
        let admitted = self.admission.admit(invocation, cancellation, work).await?;
        admitted
            .downcast::<R>()
            .map(|value| *value)
            .map_err(|_| RuntimeError::Failed {
                message: "admitted behavior returned an unexpected type".to_owned(),
                retryable: false,
            })
    }
}
