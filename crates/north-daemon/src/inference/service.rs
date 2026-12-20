//! Supervised inference for one authorized consumer.

use crate::inference::activation::Activation;
use crate::inference::mapping::{UncertainCause, child_submission, map_supervision, proposal};
use norte_core::{Accumulated, ModelRequest};
use north_extension_api::ExtensionId;
use north_inference_api::{InferenceError, InferenceRequest, InferenceService};
use north_runtime::supervisor::BoundModel;
use north_runtime::supervisor::{SupervisionError, Supervisor, admit_behavior};
use north_runtime::{ExecutionId, Owner, Store};
use north_selection::BindingAlias;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

/// Supervised inference for one authorized consumer.
pub(super) struct InferenceView<S: Store> {
    pub(super) extension: ExtensionId,
    pub(super) bindings: BTreeMap<BindingAlias, BoundModel>,
    pub(super) granted: BTreeSet<BindingAlias>,
    pub(super) supervisor: Supervisor<S>,
    pub(super) owner: Owner,
    pub(super) activation: Arc<Activation>,
    pub(super) revoked: CancellationToken,
}

#[async_trait::async_trait]
impl<S: Store + Send + Sync + 'static> InferenceService for InferenceView<S> {
    async fn infer(
        &self,
        request: InferenceRequest,
    ) -> Result<(ExecutionId, Accumulated), InferenceError> {
        self.activation.check()?;
        if !self.granted.contains(&request.binding) {
            return Err(InferenceError::Unauthorized);
        }
        let binding = self
            .bindings
            .get(&request.binding)
            .cloned()
            .ok_or_else(|| InferenceError::BindingUnavailable(request.binding.clone()))?;
        if request.request.model != *binding.reference() {
            return Err(InferenceError::ModelMismatch);
        }
        let alias = request.binding.clone();
        let native = request.request;
        let (sender, receiver) = oneshot::channel();
        let owner = self.owner.clone();
        let extension = self.extension.clone();
        let revoked = self.revoked.clone();
        let bind_binding = binding.clone();
        let bind_alias = alias.clone();
        let outer = ExecutionId::new(format!(
            "extension-inference-{}-{}",
            std::process::id(),
            crate::inference::mapping::NEXT_EXECUTION.fetch_add(1, Ordering::Relaxed)
        ))
        .map_err(|_| InferenceError::InvalidRequest)?;
        let proposal = proposal(&extension, &bind_alias, &bind_binding, &outer)?;
        let parent_key = proposal.parent_key;
        let base = proposal.base;
        let admission = admit_behavior(
            &self.supervisor,
            &owner,
            proposal.parent,
            move |execution, _, parent| {
                let expected = bind_binding.reference().clone();
                let mut attempts = 0_u64;
                let mut inference = parent.inference(revoked, move |generation: &ModelRequest| {
                    if generation.model != expected {
                        return Err(SupervisionError::Binding);
                    }
                    attempts = attempts.saturating_add(1);
                    let committed =
                        child_submission(&bind_binding, &parent_key, &base, &execution, attempts)?;
                    Ok((committed, bind_binding.clone()))
                });
                Ok::<_, InferenceError>(async move {
                    let outcome = inference.infer(native).await.map_err(map_supervision);
                    let _ = sender.send(outcome);
                })
            },
        )
        .await
        .map_err(map_supervision)?;
        let _ = admission;
        match receiver.await {
            Ok(result) => result,
            Err(_) => Err(InferenceError::ExecutionFailed {
                source: Box::new(UncertainCause),
            }),
        }
    }
}
