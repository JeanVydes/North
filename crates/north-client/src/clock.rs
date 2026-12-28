//! Injectable millisecond wall clock for RAEP frame metadata.
//!
//! Keeping time behind [`ClientClock`] avoids assuming `std::time::SystemTime`
//! on targets such as `wasm32-unknown-unknown` and makes tests deterministic.

use std::fmt;

/// Failure returned when the injected clock cannot produce a representable timestamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("client clock failed to produce a valid millisecond timestamp")]
pub struct ClockError;

/// Source of Unix-epoch millisecond timestamps attached to outbound RAEP frames.
pub trait ClientClock: Send + Sync {
    /// Current timestamp in milliseconds since the Unix epoch.
    ///
    /// # Errors
    /// Returns [`ClockError`] if the underlying clock is unavailable or overflows `i64`.
    fn now_millis(&self) -> Result<i64, ClockError>;
}

/// System wall-clock implementation for native targets.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

#[cfg(not(target_arch = "wasm32"))]
impl ClientClock for SystemClock {
    fn now_millis(&self) -> Result<i64, ClockError> {
        let elapsed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| ClockError)?;
        i64::try_from(elapsed.as_millis()).map_err(|_| ClockError)
    }
}

/// Deterministic clock returning a fixed timestamp for tests or controlled hosts.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct FixedClock {
    millis: i64,
}

impl FixedClock {
    /// Creates a clock that always returns `millis`.
    #[must_use]
    pub const fn new(millis: i64) -> Self {
        Self { millis }
    }
}

impl fmt::Debug for FixedClock {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FixedClock")
            .field("millis", &self.millis)
            .finish()
    }
}

impl ClientClock for FixedClock {
    fn now_millis(&self) -> Result<i64, ClockError> {
        Ok(self.millis)
    }
}
