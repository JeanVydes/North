//! Explicit registration of host-reconciled immediate operations.

use super::{OperationRegistrar, SupervisedWork};
use crate::{
    Behavior, InvocationContext, InvocationView, NorthDomain, OperationError, ResourceRef,
    RetentionSpec,
};
use raep_ports::{OperationHandler, OperationSpec, RuntimeFuture};
use raep_types::InvocationOutcome;
use schemars::JsonSchema;
use serde::{Serialize, de::DeserializeOwned};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

impl OperationRegistrar<'_> {
    /// Register an immediate operation with a bounded result retained by the host.
    ///
    /// # Errors
    /// Rejects invalid or unsupported operation contracts.
    pub fn register_retained<H>(
        &mut self,
        work: H,
        policy: RetentionSpec,
    ) -> Result<(), OperationError>
    where
        H: SupervisedWork + 'static,
        H::Input: DeserializeOwned + Send + JsonSchema + 'static,
        H::Output: Serialize + DeserializeOwned + JsonSchema + Send + 'static,
    {
        let result = self
            .registry
            .register_reconciled(RetainedAdapter {
                work: Arc::new(work),
                behavior: self.behavior.clone(),
                policy,
            })
            .map_err(OperationError::from);
        self.failed |= result.is_err();
        result
    }
}

struct RetainedAdapter<H> {
    work: Arc<H>,
    behavior: Behavior,
    policy: RetentionSpec,
}

impl<H: SupervisedWork> OperationSpec<NorthDomain> for RetainedAdapter<H> {
    type Input = H::Input;
    type Output = H::Output;
    fn descriptor(&self) -> crate::OperationDescriptor {
        self.work.descriptor()
    }
}

impl<H> OperationHandler<NorthDomain> for RetainedAdapter<H>
where
    H: SupervisedWork + 'static,
    H::Input: Send + 'static,
    H::Output: Serialize + DeserializeOwned + Send + 'static,
{
    fn invoke<'a>(
        &'a self,
        context: &'a InvocationContext,
        _: &'a ResourceRef,
        input: H::Input,
    ) -> RuntimeFuture<'a, InvocationOutcome<H::Output>> {
        Box::pin(async move {
            let invocation = InvocationView::from_context(context);
            let cancellation = CancellationToken::new();
            let stop = cancellation.clone();
            let work = Arc::clone(&self.work);
            self.behavior
                .admit_retained(
                    context,
                    self.work.descriptor().id,
                    self.policy,
                    cancellation,
                    async move { work.execute(invocation, stop, input).await },
                )
                .await?
        })
    }

    fn reconcile<'a>(
        &'a self,
        context: &'a InvocationContext,
        _: &'a ResourceRef,
        _: H::Input,
    ) -> RuntimeFuture<'a, InvocationOutcome<H::Output>> {
        Box::pin(async move {
            self.behavior
                .read_retained(context, self.work.descriptor().id, self.policy)
                .await?
        })
    }
}
