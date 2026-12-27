//! Retained-result slot state machine with wall-clock offset tracking across restarts.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use north_runtime::{EncodedResult, RetentionPolicy, StoreError};

use super::ResultOf;

pub(super) fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

pub(super) enum Slot {
    Vacant,
    Reserved,
    Ready {
        settled: Instant,
        elapsed_offset: Duration,
        settled_unix_ms: u64,
        body: EncodedResult,
    },
    Expired,
}

impl Slot {
    pub(super) fn try_clone(&self) -> ResultOf<Self> {
        match self {
            Self::Vacant => Ok(Self::Vacant),
            Self::Reserved => Ok(Self::Reserved),
            Self::Expired => Ok(Self::Expired),
            Self::Ready {
                settled,
                elapsed_offset,
                settled_unix_ms,
                body,
            } => {
                let copy = EncodedResult::from_persisted(
                    body.contract().clone(),
                    body.bytes(),
                    body.reservation(),
                )
                .ok_or(StoreError::Limit)?;
                Ok(Self::Ready {
                    settled: *settled,
                    elapsed_offset: *elapsed_offset,
                    settled_unix_ms: *settled_unix_ms,
                    body: copy,
                })
            }
        }
    }

    pub(super) fn reclaim_elapsed(
        &mut self,
        policy: &RetentionPolicy,
        now: Instant,
    ) -> ResultOf<()> {
        if let Self::Ready {
            settled,
            elapsed_offset,
            ..
        } = self
        {
            let since = now
                .checked_duration_since(*settled)
                .ok_or(StoreError::Corrupt)?;
            if elapsed_offset.saturating_add(since) >= policy.lifetime().duration() {
                *self = Self::Expired;
            }
        }
        Ok(())
    }
}
