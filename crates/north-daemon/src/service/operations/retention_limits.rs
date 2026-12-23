//! Production Memory budgets for explicitly retained operation results.
use north_runtime::StoreError;
use north_store_memory::{Memory, ResultLimits};
use std::{convert::Infallible, num::NonZeroUsize};

pub(super) const MAX_RESULT_BYTES: usize = 1024 * 1024;
pub(super) const MAX_TTL_MILLIS: u64 = 300_000;

pub(crate) fn memory() -> Result<Memory, StoreError<Infallible>> {
    let owner_bytes = NonZeroUsize::new(8 * MAX_RESULT_BYTES).ok_or(StoreError::Limit)?;
    let total_bytes = NonZeroUsize::new(32 * MAX_RESULT_BYTES).ok_or(StoreError::Limit)?;
    let owner_results = NonZeroUsize::new(64).ok_or(StoreError::Limit)?;
    let total_results = NonZeroUsize::new(128).ok_or(StoreError::Limit)?;
    let limits = ResultLimits::new(owner_bytes, total_bytes, owner_results, total_results)?;
    Ok(Memory::with_result_budgets(limits))
}
