//! Host-owned adapters for bounded read-only, supervised and host-retained operations.

mod retained;

use crate::{Behavior, InvocationView, OperationError};
use crate::{InvocationContext, NorthDomain, OperationRegistry, ResourceRef};
use raep_ports::{OperationHandler, OperationSpec, RuntimeFuture};
use raep_types::{InvocationOutcome, SideEffect};
use schemars::JsonSchema;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Typed cooperative work whose lifecycle is owned by the host.
pub trait SupervisedWork: OperationSpec<NorthDomain> + Send + Sync {
    /// Executes only after admission, with the authorized invocation and stop signal.
    fn execute(
        &self,
        invocation: InvocationView,
        cancellation: CancellationToken,
        input: Self::Input,
    ) -> RuntimeFuture<'_, InvocationOutcome<Self::Output>>;
}

/// A bounded registration capability for one contributor.
pub struct OperationRegistrar<'a> {
    registry: &'a mut OperationRegistry,
    behavior: Behavior,
    failed: bool,
}

impl<'a> OperationRegistrar<'a> {
    /// Constructs the host's registration capability.
    #[doc(hidden)]
    #[must_use]
    pub fn new(registry: &'a mut OperationRegistry, behavior: Behavior) -> Self {
        Self {
            registry,
            behavior,
            failed: false,
        }
    }

    /// Whether any registration attempt failed, including errors ignored by a source.
    #[doc(hidden)]
    #[must_use]
    pub fn failed(&self) -> bool {
        self.failed
    }

    /// Registers a bounded query. Mutating descriptors are rejected.
    ///
    /// # Errors
    /// Returns an error for a mutating or invalid declaration.
    pub fn register_read_only<H>(&mut self, handler: H) -> Result<(), OperationError>
    where
        H: OperationHandler<NorthDomain> + 'static,
        H::Input: DeserializeOwned + Send + JsonSchema,
        H::Output: Serialize + JsonSchema,
    {
        let descriptor = handler.descriptor();
        let result = if descriptor.side_effect == SideEffect::ReadOnly {
            self.registry
                .register(ReadOnlyAdapter {
                    handler,
                    descriptor,
                })
                .map_err(OperationError::from)
        } else {
            Err(OperationError::Unauthorized)
        };
        self.failed |= result.is_err();
        result
    }

    /// Registers work with mandatory host admission and physical settlement.
    ///
    /// # Errors
    /// Returns an error when the declaration cannot be installed.
    pub fn register_supervised<H>(&mut self, work: H) -> Result<(), OperationError>
    where
        H: SupervisedWork + 'static,
        H::Input: DeserializeOwned + Send + JsonSchema + 'static,
        H::Output: Serialize + JsonSchema + Send + 'static,
    {
        let descriptor = work.descriptor();
        let adapter = SupervisedAdapter {
            work: Arc::new(work),
            behavior: self.behavior.clone(),
            descriptor,
        };
        let result = self
            .registry
            .register(adapter)
            .map_err(OperationError::from);
        self.failed |= result.is_err();
        result
    }
}

struct ReadOnlyAdapter<H> {
    handler: H,
    descriptor: crate::OperationDescriptor,
}

impl<H: OperationHandler<NorthDomain>> OperationSpec<NorthDomain> for ReadOnlyAdapter<H> {
    type Input = H::Input;
    type Output = H::Output;

    fn descriptor(&self) -> crate::OperationDescriptor {
        self.descriptor.clone()
    }
}

impl<H: OperationHandler<NorthDomain>> OperationHandler<NorthDomain> for ReadOnlyAdapter<H> {
    fn invoke<'a>(
        &'a self,
        context: &'a InvocationContext,
        resource: &'a ResourceRef,
        input: H::Input,
    ) -> RuntimeFuture<'a, InvocationOutcome<H::Output>> {
        self.handler.invoke(context, resource, input)
    }
}

struct SupervisedAdapter<H> {
    work: Arc<H>,
    behavior: Behavior,
    descriptor: crate::OperationDescriptor,
}

impl<H: SupervisedWork> OperationSpec<NorthDomain> for SupervisedAdapter<H> {
    type Input = H::Input;
    type Output = H::Output;

    fn descriptor(&self) -> crate::OperationDescriptor {
        self.descriptor.clone()
    }
}

impl<H> OperationHandler<NorthDomain> for SupervisedAdapter<H>
where
    H: SupervisedWork + 'static,
    H::Input: Send + 'static,
    H::Output: Send + 'static,
{
    fn invoke<'a>(
        &'a self,
        context: &'a InvocationContext,
        _resource: &'a ResourceRef,
        input: H::Input,
    ) -> RuntimeFuture<'a, InvocationOutcome<H::Output>> {
        Box::pin(async move {
            let invocation = InvocationView::from_context(context);
            let cancellation = CancellationToken::new();
            let stop = cancellation.clone();
            let work = Arc::clone(&self.work);
            self.behavior
                .admit(context, cancellation, async move {
                    work.execute(invocation, stop, input).await
                })
                .await?
        })
    }
}
