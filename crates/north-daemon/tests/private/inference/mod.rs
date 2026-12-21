//! Private integration support compiling the production signing boundary.

#[path = "../../../src/inference/provenance.rs"]
mod provenance;
#[path = "../../../src/inference/signing_key.rs"]
mod signing_key;

use norte_core::{Accumulated, ModelRequest};
use north_extension_api::ExtensionId;
use north_inference_api::{ContinuityProof, EvidenceError, InferenceError, MessageProof};
pub(crate) use provenance::Provenance;

pub(crate) fn issue(
    host: &Provenance,
    extension: &ExtensionId,
    result: &Accumulated,
    deployment: &[u8; 32],
) -> Result<Option<ContinuityProof>, EvidenceError> {
    host.issue(extension, result, deployment)
}

pub(crate) fn verify(
    host: &Provenance,
    extension: &ExtensionId,
    request: &ModelRequest,
    proofs: &[MessageProof],
    deployment: &[u8; 32],
) -> Result<(), InferenceError> {
    host.verify(extension, request, proofs, deployment)
}
