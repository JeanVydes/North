//! Bounded normalization of SDK-owned payloads before retaining them in memory.

use north_runtime::{Change, State, StoreError};

use super::{Record, ResultOf};

const MAX_NATIVE_EVENTS: usize = 256;
const MAX_NATIVE_BYTES_PER_EXECUTION: usize = 256 * 1024;

pub(super) fn normalize(
    event: &norte_core::StreamEvent,
) -> ResultOf<(norte_core::StreamEvent, usize)> {
    north_record_codec::normalize_event(event)
}

// Inference payloads cannot consume the two lifecycle positions needed
// for Start and the terminal observation. They remain available at limits.
pub(super) fn prepare<'a>(
    record: &Record,
    change: Change<'a>,
) -> ResultOf<(Change<'a>, usize, usize)> {
    let Change::Observe(event) = change else {
        return Ok((change, record.native_bytes, record.native_count));
    };
    if !matches!(record.value.state(), State::Active | State::Cancelling) {
        return Err(StoreError::Conflict);
    }
    let count = record
        .native_count
        .checked_add(1)
        .ok_or(StoreError::Limit)?;
    if count > MAX_NATIVE_EVENTS {
        return Err(StoreError::Limit);
    }
    let (event, size) = normalize(event.as_ref())?;
    let bytes = record
        .native_bytes
        .checked_add(size)
        .ok_or(StoreError::Limit)?;
    if bytes > MAX_NATIVE_BYTES_PER_EXECUTION {
        return Err(StoreError::Limit);
    }
    Ok((Change::Observe(Box::new(event)), bytes, count))
}
