//! Supervised inference for one authorized consumer.

use crate::inference::activation::Activation;
use crate::inference::mapping::{UncertainCause, map_supervision, proposal};
use norte_core::{Accumulated, ModelRequest};
use north_extension_api::ExtensionId;
use north_inference_api::{InferenceError, InferenceRequest, InferenceService};
use north_runtime::supervisor::BoundModel;
use north_runtime::supervisor::{SupervisionError, Supervisor, admit_behavior};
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
    /// Token identity to the deployment that produced it, for verifiable
    /// continuity provenance within this service instance.
    pub(super) provenance: std::sync::Mutex<BTreeMap<String, [u8; 32]>>,
}

/// Native outcome carried through the supervisor's typed delivery.
struct InferenceOutcome {
    execution: Option<ExecutionId>,
    result: Result<Accumulated, InferenceError>,
}

#[async_trait::async_trait]
impl<S: Store + Send + Sync + 'static> InferenceService for InferenceView<S> {
    async fn infer(
        &self,
        request: InferenceRequest,
    ) -> Result<(ExecutionId, Accumulated), InferenceError> {
        self.activation.check()?;
        let binding = self.validate(&request)?;
        // Continuity is accepted only with verifiable provenance: each token
        // must have been produced by this service on this exact deployment.
        let deployment = binding.deployment();
        {
            let known = self
                .provenance
                .lock()
                .map_err(|_| InferenceError::IncompatibleContinuity)?;
            for token in crate::inference::mapping::request_tokens(&request.request) {
                let key = crate::inference::mapping::token_key(&token)
                    .ok_or(InferenceError::IncompatibleContinuity)?;
                match known.get(&key) {
                    Some(origin) if *origin == deployment => {}
                    _ => return Err(InferenceError::IncompatibleContinuity),
                }
            }
        }
        let request_digest = crate::inference::mapping::request_digest(&request.request)?;
        let alias = request.binding.clone();
        let native = request.request;
        // Dropping this call cancels its inference: the guard cancels the
        // token, the body stops awaiting, and dropping the child future makes
        // the supervisor cancel exactly that execution.
        let call = CancellationToken::new();
        let _call_guard = call.clone().drop_guard();
        let outer = ExecutionId::new(raep_types::ExecutionId::generate().to_string())
            .map_err(|_| InferenceError::InvalidRequest)?;
        let proposal = proposal(&self.extension, &alias, &binding, &outer, &request_digest)?;
        let parent_key = proposal.parent_key;
        let base = proposal.base;
        let owner = self.owner.clone();
        let revoked = self.revoked.clone();
        let bind_binding = binding.clone();
        let body_call = call.clone();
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
                    let child = crate::inference::mapping::child_proposal(
                        &parent_key,
                        &base,
                        &execution,
                        attempts,
                    )?;
                    // Unstamped: the dispatcher applies the deployment
                    // commitment exactly once, in its owner.
                    Ok((child, bind_binding.clone()))
                });
                Ok::<_, InferenceError>(async move {
                    let outcome = tokio::select! {
                        result = inference.infer(native) => match result {
                            Ok((execution, accumulated)) => InferenceOutcome {
                                execution: Some(execution),
                                result: Ok(accumulated),
                            },
                            Err(error) => InferenceOutcome {
                                execution: None,
                                result: Err(map_supervision(error)),
                            },
                        },
                        () = body_call.cancelled() => InferenceOutcome {
                            execution: None,
                            result: Err(InferenceError::Cancelled),
                        },
                    };
                    Box::new(outcome)
                })
            },
        )
        .await
        .map_err(map_supervision)?;
        // The typed receiver completes only after settlement and release of
        // the behavior capacity; it is the supervisor's delivery, not ours.
        let (_, delivered) = admission;
        let receiver = delivered.ok_or_else(|| InferenceError::ExecutionFailed {
            source: Box::new(UncertainCause),
        })?;
        let outcome = *receiver
            .await
            .map_err(|_| InferenceError::ExecutionFailed {
                source: Box::new(UncertainCause),
            })?;
        match outcome.result {
            Ok(accumulated) => {
                self.remember_tokens(&accumulated, deployment);
                let execution =
                    outcome
                        .execution
                        .ok_or_else(|| InferenceError::ExecutionFailed {
                            source: Box::new(UncertainCause),
                        })?;
                Ok((execution, accumulated))
            }
            Err(error) => Err(error),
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
        binding
            .capabilities()
            .check_request(binding.reference(), &request.request)
            .map_err(|_| InferenceError::InvalidRequest)?;
        crate::inference::mapping::bounded(&request.request)?;
        Ok(binding)
    }

    fn remember_tokens(&self, accumulated: &Accumulated, deployment: [u8; 32]) {
        let Ok(mut known) = self.provenance.lock() else {
            return;
        };
        for token in crate::inference::mapping::result_tokens(accumulated) {
            if let Some(key) = crate::inference::mapping::token_key(&token) {
                known.insert(key, deployment);
            }
        }
    }
}
