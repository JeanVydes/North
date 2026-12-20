//! Activation gate for host inference services.

use north_inference_api::InferenceError;
use std::sync::Mutex;

/// Lifecycle phase of host inference services.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    NotReady,
    Active,
    ShuttingDown,
}

/// Shared activation gate: inference is admitted only while active.
pub(crate) struct Activation {
    phase: Mutex<Phase>,
}

impl Activation {
    pub(crate) fn new() -> Self {
        Self {
            phase: Mutex::new(Phase::NotReady),
        }
    }

    pub(crate) fn activate(&self) {
        if let Ok(mut phase) = self.phase.lock() {
            *phase = Phase::Active;
        }
    }

    pub(crate) fn shutdown(&self) {
        if let Ok(mut phase) = self.phase.lock() {
            *phase = Phase::ShuttingDown;
        }
    }

    pub(super) fn check(&self) -> Result<(), InferenceError> {
        match self.phase.lock() {
            Ok(phase) => match *phase {
                Phase::NotReady => Err(InferenceError::NotReady),
                Phase::Active => Ok(()),
                Phase::ShuttingDown => Err(InferenceError::ShuttingDown),
            },
            Err(_) => Err(InferenceError::NotReady),
        }
    }
}
