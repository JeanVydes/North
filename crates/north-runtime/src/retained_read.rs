//! Pure retained-read checks for storage adapters.
//!
//! Check scope and physical row/slot integrity before applying these rules.
//! They neither sample a clock nor record an expiry proof.

use crate::{Outcome, RetainedStatus, RetentionPolicy, State, StoreError, Stored, UtcMillis};

/// Classify a record without a completed result or expiration deadline.
///
/// # Errors
/// A reservation must exist exactly when an opted-in execution is pending;
/// opted-in completed work must have a validated result or expired proof.
pub fn without_result<E>(
    state: State,
    policy: Option<&RetentionPolicy>,
    reserved: bool,
) -> Stored<RetainedStatus, E> {
    let pending = !matches!(state, State::Terminal(_));
    if reserved != (pending && policy.is_some())
        || (state == State::Terminal(Outcome::Completed) && policy.is_some())
    {
        return Err(StoreError::Corrupt);
    }
    Ok(if pending {
        RetainedStatus::Pending
    } else {
        RetainedStatus::Absent
    })
}

/// Validate the canonical deadline before considering expiry proof.
///
/// # Errors
/// Rejects a result without its admitted policy, a non-completed record, or a
/// deadline that predates its admitted duration.
pub fn validate_deadline<E>(
    state: State,
    policy: Option<&RetentionPolicy>,
    deadline: UtcMillis,
) -> Stored<&RetentionPolicy, E> {
    let policy = policy.ok_or(StoreError::Corrupt)?;
    if state != State::Terminal(Outcome::Completed) || deadline.get() < policy.ttl().get() {
        return Err(StoreError::Corrupt);
    }
    Ok(policy)
}

/// Decision about expiry after the adapter verified the stored shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expiry {
    /// A prior authoritative sample already proves expiry.
    Confirmed,
    /// Expiry is not proven and a trusted clock sample is needed.
    NeedsSample,
    /// The supplied sample proves first expiry, not yet recorded by the store.
    Observed(UtcMillis),
    /// A current sample permits reading the still-retained body.
    Ready,
}

/// Classify a validated deadline using the confirmed floor and optional sample.
///
/// # Errors
/// Reclaimed data requires a prior confirmed expiry; an unexpired body must
/// not be read using a sample that precedes the confirmed floor.
pub fn expiry<E>(
    deadline: UtcMillis,
    reclaimed: bool,
    floor: Option<UtcMillis>,
    sample: Option<UtcMillis>,
) -> Stored<Expiry, E> {
    if floor.is_some_and(|prior| deadline <= prior) {
        return Ok(Expiry::Confirmed);
    }
    if reclaimed {
        return Err(StoreError::Corrupt);
    }
    let Some(sample) = sample else {
        return Ok(Expiry::NeedsSample);
    };
    if floor.is_some_and(|prior| sample < prior) {
        return Err(StoreError::ClockRollback);
    }
    if deadline <= sample {
        return Ok(Expiry::Observed(sample));
    }
    Ok(Expiry::Ready)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{InvalidInput, ResultContract, ResultTtl};
    use std::{convert::Infallible, num::NonZeroU32};

    fn utc(value: u64) -> UtcMillis {
        UtcMillis::from_unix_millis(value)
    }

    #[test]
    fn deadline_validation_precedes_even_confirmed_expiry() -> Result<(), InvalidInput> {
        let policy = RetentionPolicy::new(
            ResultContract::new("result", NonZeroU32::MIN)?,
            ResultTtl::new(151)?,
            std::num::NonZeroUsize::MIN.saturating_add(16_383),
        );
        assert!(matches!(
            validate_deadline::<Infallible>(
                State::Terminal(Outcome::Completed),
                Some(&policy),
                utc(150)
            ),
            Err(StoreError::Corrupt)
        ));
        assert!(matches!(
            without_result::<Infallible>(State::Terminal(Outcome::Completed), Some(&policy), false),
            Err(StoreError::Corrupt)
        ));
        assert!(matches!(
            without_result::<Infallible>(State::Active, Some(&policy), false),
            Err(StoreError::Corrupt)
        ));
        assert!(matches!(
            without_result::<Infallible>(State::Terminal(Outcome::Completed), None, false),
            Ok(RetainedStatus::Absent)
        ));
        Ok(())
    }

    #[test]
    fn observed_expiry_is_not_confirmed_until_it_is_in_the_floor() {
        let classify = expiry::<Infallible>;
        assert!(matches!(
            classify(utc(100), false, Some(utc(50)), None),
            Ok(Expiry::NeedsSample)
        ));
        assert!(matches!(
            classify(utc(100), false, Some(utc(50)), Some(utc(200))),
            Ok(Expiry::Observed(observed)) if observed == utc(200)
        ));
        assert!(matches!(
            classify(utc(100), false, Some(utc(50)), Some(utc(100))),
            Ok(Expiry::Observed(observed)) if observed == utc(100)
        ));
        assert!(matches!(
            classify(utc(150), true, Some(utc(100)), Some(utc(200))),
            Err(StoreError::Corrupt)
        ));
        assert!(matches!(
            classify(utc(150), true, Some(utc(200)), Some(utc(125))),
            Ok(Expiry::Confirmed)
        ));
        assert!(matches!(
            classify(utc(300), false, Some(utc(200)), Some(utc(125))),
            Err(StoreError::ClockRollback)
        ));
    }
}
