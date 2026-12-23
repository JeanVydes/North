//! Self-contained authentication of native continuity issuance.

use crate::inference::signing_key::SigningKey;
use hmac::{Hmac, Mac};
use norte_core::{Accumulated, ContinuityToken, ModelRequest, Part};
use north_extension_api::ExtensionId;
use north_inference_api::{
    ContinuityLimits, ContinuityProof, EvidenceError, InferenceError, MessageProof,
};
use sha2::Sha256;
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::Path;

const MAX_TOKENS: usize = ContinuityLimits::DEFAULT.max_tokens;
const MAX_TOKEN_BYTES: usize = ContinuityLimits::DEFAULT.max_token_bytes;
/// Maximum JSON+base64 envelope bytes for a single [`MAX_TOKEN_BYTES`] token.
const MAX_ENCODED_TOKEN_BYTES: usize = 90 * 1024;
const MAX_PARTS: usize = 65_536;
const MAX_DEPTH: usize = 64;
type Signature = Hmac<Sha256>;

/// Instance authority. Without an instance directory it is ephemeral.
pub(crate) struct Provenance(SigningKey);

impl Provenance {
    /// Returns the effective host continuity bounds enforced by [`Self`].
    #[must_use]
    pub(crate) const fn limits() -> ContinuityLimits {
        ContinuityLimits::DEFAULT
    }

    pub(crate) fn open(root: Option<&Path>) -> io::Result<Self> {
        SigningKey::open(root).map(Self)
    }

    fn signature(
        &self,
        extension: &ExtensionId,
        deployment: &[u8; 32],
        tokens: &[&ContinuityToken],
    ) -> Result<Signature, EvidenceError> {
        if tokens.len() > MAX_TOKENS {
            return Err(EvidenceError);
        }
        let mut mac = Signature::new_from_slice(self.0.bytes()).map_err(|_| EvidenceError)?;
        field(&mut mac, b"north:continuity-proof:v1");
        field(&mut mac, extension.as_str().as_bytes());
        field(&mut mac, deployment);
        field(&mut mac, &(tokens.len() as u64).to_be_bytes());
        for token in tokens {
            if token.len() > MAX_TOKEN_BYTES {
                return Err(EvidenceError);
            }
            let mut encoded = BoundedBytes(Vec::new());
            serde_json::to_writer(&mut encoded, token).map_err(|_| EvidenceError)?;
            field(&mut mac, &encoded.0);
        }
        Ok(mac)
    }

    pub(super) fn issue(
        &self,
        extension: &ExtensionId,
        result: &Accumulated,
        deployment: &[u8; 32],
    ) -> Result<Option<ContinuityProof>, EvidenceError> {
        let tokens = collect(&result.parts)?;
        if tokens.is_empty() {
            return Ok(None);
        }
        let signature = self.signature(extension, deployment, &tokens)?;
        Ok(Some(ContinuityProof::sign(signature)))
    }

    pub(super) fn verify(
        &self,
        extension: &ExtensionId,
        request: &ModelRequest,
        proofs: &[MessageProof],
        deployment: &[u8; 32],
    ) -> Result<(), InferenceError> {
        if proofs.len() > request.messages.len() {
            return Err(InferenceError::IncompatibleContinuity);
        }
        let mut total = 0_usize;
        for message in &request.messages {
            let tokens = collect(&message.parts).map_err(|_| InferenceError::InvalidRequest)?;
            total = total.saturating_add(tokens.len());
            if total > MAX_TOKENS {
                return Err(InferenceError::InvalidRequest);
            }
        }
        let mut indexed = BTreeMap::new();
        for proof in proofs {
            if proof.index >= request.messages.len()
                || indexed.insert(proof.index, &proof.proof).is_some()
            {
                return Err(InferenceError::IncompatibleContinuity);
            }
        }
        for (index, message) in request.messages.iter().enumerate() {
            let tokens = collect(&message.parts).map_err(|_| InferenceError::InvalidRequest)?;
            match (tokens.is_empty(), indexed.remove(&index)) {
                (true, None) => {}
                (false, Some(proof)) => {
                    let signature = self
                        .signature(extension, deployment, &tokens)
                        .map_err(|_| InferenceError::InvalidRequest)?;
                    if !proof.verify(signature) {
                        return Err(InferenceError::IncompatibleContinuity);
                    }
                }
                _ => return Err(InferenceError::IncompatibleContinuity),
            }
        }
        Ok(())
    }
}

fn field(mac: &mut Signature, bytes: &[u8]) {
    mac.update(&(bytes.len() as u64).to_be_bytes());
    mac.update(bytes);
}

struct BoundedBytes(Vec<u8>);

impl Write for BoundedBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.0.len().saturating_add(bytes.len()) > MAX_ENCODED_TOKEN_BYTES {
            return Err(io::Error::other("continuity token exceeds its bound"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn collect(parts: &[Part]) -> Result<Vec<&ContinuityToken>, EvidenceError> {
    let mut tokens = Vec::new();
    let mut count = 0_usize;
    for part in parts {
        part.try_visit_continuity(MAX_DEPTH, MAX_PARTS, &mut count, &mut |token| {
            if tokens.len() >= MAX_TOKENS {
                return Err(norte_core::Error::InvalidInput(
                    "continuity token count exceeds host bound".to_owned(),
                ));
            }
            tokens.push(token);
            Ok(())
        })
        .map_err(|_| EvidenceError)?;
    }
    Ok(tokens)
}
