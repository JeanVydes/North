//! Bounded continuity provenance within one inference service instance.

use crate::inference::mapping::{request_tokens, result_tokens, token_key};
use norte_core::{Accumulated, ModelRequest};
use north_inference_api::InferenceError;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Maximum retained token identities per service instance.
const MAX_ENTRIES: usize = 4096;
/// Maximum tokens processed from one request or result.
const MAX_TOKENS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    Deployment([u8; 32]),
    Contradicted,
}

#[derive(Default)]
struct Entries {
    by_key: BTreeMap<String, Origin>,
    saturated: bool,
}

/// Maps each opaque token identity to the deployment that produced it.
///
/// Guarantees, precisely: within one running service instance a token is
/// accepted only when it was produced by the same deployment. Unknown tokens
/// (including every token after a daemon restart, since nothing here is
/// durable), contradictory tokens and tokens recorded for another deployment
/// are rejected. Storage and per-request processing are bounded; once
/// saturated, continuity is refused instead of evicting evidence. Complete
/// native messages are never modified: only token identities are hashed.
pub(super) struct Provenance {
    entries: Mutex<Entries>,
}

impl Provenance {
    pub(super) fn new() -> Self {
        Self {
            entries: Mutex::new(Entries::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Entries> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Accepts a request only when every carried token is known for the
    /// selected deployment.
    pub(super) fn verify(
        &self,
        request: &ModelRequest,
        deployment: [u8; 32],
    ) -> Result<(), InferenceError> {
        let tokens = request_tokens(request, MAX_TOKENS);
        if tokens.is_empty() {
            return Ok(());
        }
        let entries = self.lock();
        if entries.saturated {
            return Err(InferenceError::CapacityExceeded);
        }
        for token in &tokens {
            let key = token_key(token).ok_or(InferenceError::IncompatibleContinuity)?;
            match entries.by_key.get(&key) {
                Some(Origin::Deployment(origin)) if *origin == deployment => {}
                _ => return Err(InferenceError::IncompatibleContinuity),
            }
        }
        Ok(())
    }

    /// Records tokens produced by a settled inference.
    ///
    /// # Errors
    /// Returns an error when provenance can no longer be recorded, so a
    /// required record is never silently dropped.
    pub(super) fn record(
        &self,
        accumulated: &Accumulated,
        deployment: [u8; 32],
    ) -> Result<(), InferenceError> {
        let tokens = result_tokens(accumulated, MAX_TOKENS);
        if tokens.is_empty() {
            return Ok(());
        }
        let mut entries = self.lock();
        for token in &tokens {
            let Some(key) = token_key(token) else {
                entries.saturated = true;
                return Err(InferenceError::CapacityExceeded);
            };
            match entries.by_key.get(&key) {
                Some(Origin::Deployment(origin)) if *origin == deployment => {}
                Some(_) => {
                    entries.by_key.insert(key, Origin::Contradicted);
                }
                None => {
                    if entries.by_key.len() >= MAX_ENTRIES {
                        entries.saturated = true;
                        return Err(InferenceError::CapacityExceeded);
                    }
                    entries.by_key.insert(key, Origin::Deployment(deployment));
                }
            }
        }
        Ok(())
    }
}
