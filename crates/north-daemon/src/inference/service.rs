//! Supervised inference for one authorized consumer.

use crate::inference::activation::Activation;
use crate::inference::mapping::{UncertainCause, map_failure, map_supervision, proposal};
use crate::inference::provenance::Provenance;
use north_extension_api::ExtensionId;
use north_inference_api::{
    ContinuityLimits, InferenceError, InferenceFailure, InferenceRequest, InferenceResult,
    InferenceService, InferenceStream,
};
use north_runtime::supervisor::{
    BoundModel, Supervisor, generate_supervised, generate_supervised_stream,
};
use north_runtime::{ExecutionId, Owner, Store, Submission};
use north_selection::BindingAlias;
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Bounded live event buffer per supervised streaming inference call.
const STREAM_EVENT_BUFFER: NonZeroUsize = match NonZeroUsize::new(64) {
    Some(value) => value,
    None => NonZeroUsize::MIN,
};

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
    pub(super) blobs: Arc<dyn norte::BlobStore>,
}

#[async_trait::async_trait]
impl<S: Store + Send + Sync + 'static> InferenceService for InferenceView<S> {
    async fn infer(&self, request: InferenceRequest) -> Result<InferenceResult, InferenceError> {
        let (binding, deployment, parent, mut model_request) = self.prepare(request)?;
        self.resolve_media_blobs(&binding, &mut model_request)
            .await?;
        // Dropping this call cancels its execution: the guard cancels the
        // token, and the execution's stop token observes it.
        let call = self.revoked.child_token();
        let _call_guard = call.clone().drop_guard();
        let (execution, receiver) = generate_supervised(
            &self.supervisor,
            &self.owner,
            parent,
            binding,
            model_request,
            call,
            self.revoked.clone(),
        )
        .await
        .map_err(map_supervision)?;
        let outcome = receiver
            .await
            .map_err(|_| InferenceError::execution(UncertainCause))?;
        if self.revoked.is_cancelled() {
            return Err(InferenceError::Unauthorized);
        }
        match outcome {
            Ok(accumulated) => {
                let continuity = self
                    .provenance
                    .issue(&self.extension, &accumulated, &deployment);
                Ok(InferenceResult {
                    execution,
                    accumulated,
                    continuity,
                })
            }
            Err(failure) => Err(map_failure(failure)),
        }
    }

    async fn infer_stream(
        &self,
        request: InferenceRequest,
    ) -> Result<InferenceStream, InferenceError> {
        let (binding, deployment, parent, mut model_request) = self.prepare(request)?;
        self.resolve_media_blobs(&binding, &mut model_request)
            .await?;
        let call = self.revoked.child_token();
        // Admission can outlive the future waiting for its receipt.
        let admission = call.clone().drop_guard();
        let supervised = generate_supervised_stream(
            &self.supervisor,
            &self.owner,
            parent,
            binding,
            model_request,
            call.clone(),
            self.revoked.clone(),
            STREAM_EVENT_BUFFER,
        )
        .await
        .map_err(map_supervision)?;
        let execution = supervised.execution;
        let finish_execution = execution.clone();
        let provenance = Arc::clone(&self.provenance);
        let extension = self.extension.clone();
        let finish_revoked = self.revoked.clone();
        let outcome = supervised.outcome;
        let stream = InferenceStream::new(
            execution,
            supervised.events,
            supervised.dropped_events,
            call,
            self.revoked.clone(),
            async move {
                let settled = outcome.await.map_err(|_| InferenceFailure {
                    error: InferenceError::execution(UncertainCause),
                    partial: None,
                })?;
                if finish_revoked.is_cancelled() {
                    return Err(InferenceFailure {
                        error: InferenceError::Unauthorized,
                        partial: None,
                    });
                }
                match settled.result {
                    Ok(accumulated) => {
                        let continuity = provenance.issue(&extension, &accumulated, &deployment);
                        Ok(InferenceResult {
                            execution: finish_execution,
                            accumulated,
                            continuity,
                        })
                    }
                    Err(failure) => Err(InferenceFailure {
                        error: map_failure(failure),
                        partial: settled.partial.map(Box::new),
                    }),
                }
            },
        );
        // The handle now owns cancellation through terminal settlement.
        admission.disarm();
        Ok(stream)
    }

    fn continuity_limits(&self) -> ContinuityLimits {
        Provenance::limits()
    }
}

impl<S: Store> InferenceView<S> {
    fn prepare(
        &self,
        request: InferenceRequest,
    ) -> Result<(BoundModel, [u8; 32], Submission, norte_core::ModelRequest), InferenceError> {
        self.activation.check()?;
        let binding = self.validate(&request)?;
        let deployment = binding.deployment();
        self.provenance.verify(
            &self.extension,
            &request.request,
            &request.continuity,
            &deployment,
        )?;
        let request_digest = crate::inference::mapping::request_digest(&request.request)?;
        let outer = ExecutionId::new(raep_types::ExecutionId::generate().to_string())
            .map_err(|_| InferenceError::InvalidRequest)?;
        let built = proposal(
            &self.extension,
            &request.binding,
            &binding,
            &outer,
            &request_digest,
        )?;
        Ok((binding, deployment, built.parent, request.request))
    }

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
        binding
            .capabilities()
            .validate_request(&request.request)
            .map_err(|_| InferenceError::InvalidRequest)?;
        Ok(binding)
    }

    async fn resolve_media_blobs(
        &self,
        binding: &BoundModel,
        request: &mut norte_core::ModelRequest,
    ) -> Result<(), InferenceError> {
        let mut resolved_any = false;
        for message in &mut request.messages {
            for part in &mut message.parts {
                if let norte_core::Part::Media(media) = part
                    && let norte_core::MediaSource::Blob(blob_id) = media.source
                {
                    let bytes = self
                        .blobs
                        .get(blob_id)
                        .await
                        .map_err(|_| InferenceError::InvalidRequest)?;
                    if norte_core::BlobId::of(&bytes) != blob_id {
                        return Err(InferenceError::InvalidRequest);
                    }
                    media.source = norte_core::MediaSource::Inline(bytes);
                    resolved_any = true;
                }
            }
        }
        if resolved_any {
            binding
                .capabilities()
                .check_request(binding.reference(), request)
                .map_err(|_| InferenceError::InvalidRequest)?;
            binding
                .capabilities()
                .validate_request(request)
                .map_err(|_| InferenceError::InvalidRequest)?;
        }
        Ok(())
    }
}
