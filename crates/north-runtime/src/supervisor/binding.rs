//! Tie the native SDK port to the host's deployment commitment.
use crate::{Fingerprint, InvalidInput, Submission};
use norte_core::{ContinuityAdapter, Digest, Model, ModelRef, ModelRequest, ReplayDecision};
use std::sync::Arc;

/// Resolved SDK port and its non-secret deployment identity. Not a grant.
///
/// Only the trusted host constructs this pair. The deployment digest must
/// cover the effective service, wire, endpoint and policy revision. The SDK
/// Model port exposes no transport details; North cannot attest those inputs.
/// Different implementations may share a dispatcher, not an implicit route.
#[derive(Clone)]
pub struct BoundModel {
    pub(super) port: Arc<dyn Model>,
    reference: ModelRef,
    deployment: [u8; 32],
}

impl BoundModel {
    /// Capture the resolved identity before accepting any request.
    #[must_use]
    pub fn new(port: Arc<dyn Model>, deployment: [u8; 32]) -> Self {
        Self {
            reference: port.reference().clone(),
            port,
            deployment,
        }
    }

    /// Native identity captured at composition.
    #[must_use]
    pub const fn reference(&self) -> &ModelRef {
        &self.reference
    }

    /// Effective generation capabilities of the authorized binding.
    #[must_use]
    pub fn capabilities(&self) -> &norte_core::GenerationCapabilities {
        self.port.capabilities()
    }

    /// Continuity adapter contained in the authorized model binding.
    ///
    /// This accessor exposes only replay policy. It does not expose the model
    /// port and cannot be used to issue inference requests.
    #[must_use]
    pub fn continuity(&self) -> &dyn ContinuityAdapter {
        self.port.continuity()
    }

    /// Reproduce the persisted receipt for reconciliation only. Submit
    /// takes the original **unstamped** proposal. The host commits to the
    /// exact effective input and permission scope; North additionally binds
    /// deployment and native identity without changing the stable key.
    /// Prior unstamped receipts conflict, never silently become fresh work.
    ///
    /// # Errors
    /// Rejects a changed port identity or an unrepresentable commitment.
    pub fn commitment(&self, proposal: &Submission) -> Result<Submission, InvalidInput> {
        if self.port.reference() != &self.reference {
            return Err(InvalidInput::Identity);
        }
        let mut bytes = b"north:inference:v1".to_vec();
        bytes.extend_from_slice(&self.deployment);
        for field in [
            self.reference.provider.as_str(),
            self.reference.model.as_str(),
            proposal.fingerprint().as_str(),
        ] {
            let len = u16::try_from(field.len()).map_err(|_| InvalidInput::Identity)?;
            bytes.extend_from_slice(&len.to_be_bytes());
            bytes.extend_from_slice(field.as_bytes());
        }
        Ok(Submission::new(
            proposal.session().cloned(),
            proposal.key().clone(),
            Fingerprint::new(Digest::of(&bytes).to_hex())?,
            proposal.execution().clone(),
        ))
    }

    /// Non-secret commitment supplied by the host for this effective deployment.
    /// It is not an execution grant or evidence that an arbitrary native token originated here.
    #[must_use]
    pub const fn deployment(&self) -> [u8; 32] {
        self.deployment
    }

    // Never silently edit the request after the host has committed to it.
    pub(super) fn accepts(&self, input: &ModelRequest, previous: Option<[u8; 32]>) -> bool {
        let replay = previous.is_none_or(|stamp| stamp == self.deployment);
        let mut visited_parts = 0_usize;
        input.model == self.reference
            && self.port.reference() == &input.model
            && input.messages.iter().all(|message| {
                message
                    .try_visit_continuity(64, usize::MAX, &mut visited_parts, &mut |token| {
                        if deployment_allows_replay(replay, || {
                            self.port
                                .continuity()
                                .replay(&input.model, &input.messages, token)
                        }) {
                            Ok(())
                        } else {
                            Err(norte_core::Error::ContinuityBlocked(
                                "deployment or adapter rejected continuity replay".to_owned(),
                            ))
                        }
                    })
                    .is_ok()
            })
    }
}

fn deployment_allows_replay(same: bool, sdk: impl FnOnce() -> ReplayDecision) -> bool {
    same && matches!(sdk(), ReplayDecision::Replay)
}

#[test]
fn exact_sdk_scope_does_not_authorize_a_deployment_change() -> Result<(), norte_core::Error> {
    use norte_core::{ContinuityScope, ContinuityToken, WireFamily};
    let reference = ModelRef::new("same".parse()?, "identity".parse()?);
    let token = ContinuityToken::new(
        WireFamily::new("fixture")?,
        ContinuityScope::Exact(reference.clone()),
        1,
        vec![42],
    );
    let current = [2; 32];
    let sdk = || ReplayDecision::default_for(&reference, &token);
    assert_eq!(sdk(), ReplayDecision::Replay);
    assert!(!deployment_allows_replay([1; 32] == current, sdk));
    assert!(deployment_allows_replay([2; 32] == current, sdk));
    Ok(())
}
