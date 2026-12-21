//! Supervised inference for one authorized consumer.

use crate::inference::activation::Activation;
use crate::inference::mapping::{map_supervision, proposal};
use crate::inference::provenance::Provenance;
use norte_core::Accumulated;
use north_extension_api::ExtensionId;
use north_inference_api::{InferenceError, InferenceRequest, InferenceService};
use north_runtime::supervisor::BoundModel;
use north_runtime::supervisor::{Supervisor, generate_supervised};
use north_runtime::{ExecutionId, Owner, Store};
use north_selection::BindingAlias;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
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
    pub(super) provenance: Arc<Provenance>,
}

#[async_trait::async_trait]
impl<S: Store + Send + Sync + 'static> InferenceService for InferenceView<S> {
    async fn infer(
        &self,
        request: InferenceRequest,
    ) -> Result<(ExecutionId, Accumulated), InferenceError> {
        self.activation.check()?;
        let binding = self.validate(&request)?;
        let deployment = binding.deployment();
        self.provenance
            .verify(&self.extension, &request.request, deployment)?;
        let request_digest = crate::inference::mapping::request_digest(&request.request)?;
        let outer = ExecutionId::new(raep_types::ExecutionId::generate().to_string())
            .map_err(|_| InferenceError::InvalidRequest)?;
        let proposal = proposal(
            &self.extension,
            &request.binding,
            &binding,
            &outer,
            &request_digest,
        )?;
        // Dropping this call cancels its execution: the guard cancels the
        // token, and the execution's stop token observes it.
        let call = self.revoked.child_token();
        let _call_guard = call.clone().drop_guard();
        let (execution, receiver) = generate_supervised(
            &self.supervisor,
            &self.owner,
            proposal.parent,
            binding,
            request.request,
            call,
            self.revoked.clone(),
        )
        .await
        .map_err(map_supervision)?;
        let outcome = receiver
            .await
            .map_err(|_| InferenceError::ExecutionFailed {
                source: Box::new(crate::inference::mapping::UncertainCause),
            })?;
        match outcome {
            Ok(accumulated) => {
                // Provenance loss never rewrites a committed execution as a
                // rejected admission: the native result is delivered whole and
                // future unverifiable continuity is refused instead.
                let keys = crate::inference::provenance::result_keys(&accumulated);
                if !keys.is_empty() {
                    let provenance = Arc::clone(&self.provenance);
                    let extension = self.extension.clone();
                    let _recorded = tokio::task::spawn_blocking(move || {
                        provenance.record(&extension, keys, deployment)
                    })
                    .await;
                }
                Ok((execution, accumulated))
            }
            Err(failure) => Err(crate::inference::mapping::map_failure(failure)),
        }
    }
}

impl<S: Store> InferenceView<S> {
    fn validate(&self, request: &InferenceRequest) -> Result<BoundModel, InferenceError> {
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
        // Structural bounds run before any capability walk over the request.
        crate::inference::bounds::bounded(&request.request)?;
        binding
            .capabilities()
            .check_request(binding.reference(), &request.request)
            .map_err(|_| InferenceError::InvalidRequest)?;
        Ok(binding)
    }
}
