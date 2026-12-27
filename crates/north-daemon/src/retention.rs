//! Operator-configured budgets for host-retained operation results.
//!
//! The defaults keep one 1 MiB result for up to five minutes, with 8 MiB and
//! 64 results per owner and 32 MiB and 128 results in the whole store.
//! Absolute safety constraints are nonzero limits, `owner_bytes <=
//! total_bytes`, `owner_results <= total_results` and `max_result_bytes <=
//! owner_bytes`. All other values are operator policy; changing them applies
//! to future admissions and never invalidates already admitted results.

use north_runtime::StoreError;
use north_store_memory::{Memory, ResultLimits};
use serde::Deserialize;
use std::{
    convert::Infallible,
    num::{NonZeroU64, NonZeroUsize},
};

const DEFAULT_MAX_RESULT_BYTES: usize = 1024 * 1024;
const DEFAULT_MAX_TTL_MILLIS: u64 = 300_000;
const DEFAULT_OWNER_BYTES: usize = 8 * 1024 * 1024;
const DEFAULT_TOTAL_BYTES: usize = 32 * 1024 * 1024;
const DEFAULT_OWNER_RESULTS: usize = 64;
const DEFAULT_TOTAL_RESULTS: usize = 128;

/// Effective retention limits accepted by this daemon.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct RetentionLimits {
    pub(crate) max_result_bytes: NonZeroUsize,
    pub(crate) max_ttl_millis: NonZeroU64,
    pub(crate) owner_bytes: NonZeroUsize,
    pub(crate) total_bytes: NonZeroUsize,
    pub(crate) owner_results: NonZeroUsize,
    pub(crate) total_results: NonZeroUsize,
}

impl Default for RetentionLimits {
    fn default() -> Self {
        let nonzero = |value: usize| NonZeroUsize::new(value).unwrap_or(NonZeroUsize::MIN);
        let ttl = NonZeroU64::new(DEFAULT_MAX_TTL_MILLIS).unwrap_or(NonZeroU64::MIN);
        Self {
            max_result_bytes: nonzero(DEFAULT_MAX_RESULT_BYTES),
            max_ttl_millis: ttl,
            owner_bytes: nonzero(DEFAULT_OWNER_BYTES),
            total_bytes: nonzero(DEFAULT_TOTAL_BYTES),
            owner_results: nonzero(DEFAULT_OWNER_RESULTS),
            total_results: nonzero(DEFAULT_TOTAL_RESULTS),
        }
    }
}

impl RetentionLimits {
    /// Whether the relationships required to reserve a result are coherent.
    #[must_use]
    pub(crate) fn valid(&self) -> bool {
        self.owner_bytes <= self.total_bytes
            && self.owner_results <= self.total_results
            && self.max_result_bytes <= self.owner_bytes
    }

    /// Maximum encoded bytes for one retained result.
    #[must_use]
    pub(crate) fn max_result_bytes(&self) -> usize {
        self.max_result_bytes.get()
    }

    /// Maximum retention lifetime in milliseconds.
    #[must_use]
    pub(crate) fn max_ttl_millis(&self) -> u64 {
        self.max_ttl_millis.get()
    }

    /// Converts these retention settings into store-level [`ResultLimits`].
    ///
    /// # Errors
    /// Returns [`StoreError::Limit`] for an invalid budget relationship.
    pub(crate) fn result_limits(&self) -> Result<ResultLimits, StoreError<Infallible>> {
        if !self.valid() {
            return Err(StoreError::Limit);
        }
        ResultLimits::new(
            self.owner_bytes,
            self.total_bytes,
            self.owner_results,
            self.total_results,
        )
    }

    /// Builds the Memory store with these explicit retained-result budgets.
    ///
    /// # Errors
    /// Returns [`StoreError::Limit`] for an invalid budget relationship.
    pub(crate) fn memory(&self) -> Result<Memory, StoreError<Infallible>> {
        Ok(Memory::with_result_budgets(self.result_limits()?))
    }
}
