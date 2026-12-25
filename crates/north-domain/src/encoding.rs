//! Bounded JSON size accounting shared by North protocol adapters.
//!
//! Serialized sizes are counted through a streaming [`std::io::Write`]
//! implementation: no intermediate representation of the encoded value is
//! materialized merely to measure or bound it. The same mechanism serves
//! output budgets, early-event buffering, daemon submission bounds and
//! Conversation read pages.

use std::io::{self, Write};

/// Failure while measuring a serialized value.
#[derive(Debug, thiserror::Error)]
pub enum EncodingError {
    /// The value could not be serialized as JSON.
    #[error("value could not be serialized")]
    Invalid(#[source] serde_json::Error),
    /// The serialized representation exceeded the supplied byte limit.
    #[error("serialized value exceeds its byte limit")]
    Limit,
}

/// Counts the exact JSON byte length of `value` without allocating its
/// serialized representation.
///
/// # Errors
/// Returns [`EncodingError::Invalid`] if `value` cannot be serialized.
pub fn encoded_len<T: serde::Serialize + ?Sized>(value: &T) -> Result<usize, EncodingError> {
    encoded_len_limited(value, usize::MAX)
}

/// Counts the exact JSON byte length of `value`, stopping as soon as it would
/// exceed `limit`.
///
/// # Errors
/// Returns [`EncodingError::Limit`] when the value exceeds `limit` and
/// [`EncodingError::Invalid`] when it cannot be serialized.
pub fn encoded_len_limited<T: serde::Serialize + ?Sized>(
    value: &T,
    limit: usize,
) -> Result<usize, EncodingError> {
    struct Counter {
        bytes: usize,
        limit: usize,
        exceeded: bool,
    }
    impl Write for Counter {
        fn write(&mut self, chunk: &[u8]) -> io::Result<usize> {
            let Some(next) = self.bytes.checked_add(chunk.len()) else {
                self.exceeded = true;
                return Err(io::Error::other("serialized size overflow"));
            };
            if next > self.limit {
                self.exceeded = true;
                return Err(io::Error::other("serialized size limit"));
            }
            self.bytes = next;
            Ok(chunk.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter {
        bytes: 0,
        limit,
        exceeded: false,
    };
    match serde_json::to_writer(&mut counter, value) {
        Ok(()) => Ok(counter.bytes),
        Err(_) if counter.exceeded => Err(EncodingError::Limit),
        Err(error) => Err(EncodingError::Invalid(error)),
    }
}
