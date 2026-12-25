//! Streaming JSON size accounting oracles.

use north_domain::{EncodingError, encoded_len, encoded_len_limited};

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

#[test]
fn counts_exact_encoded_bytes_without_allocation() -> Check {
    // Quotes are included; `café` is five UTF-8 bytes.
    assert_eq!(encoded_len(&"café")?, 7);
    assert_eq!(encoded_len_limited(&"café", 7)?, 7);
    Ok(())
}

#[test]
fn limited_counting_stops_when_the_limit_is_exceeded() {
    assert!(matches!(
        encoded_len_limited(&"café", 6),
        Err(EncodingError::Limit)
    ));
    assert!(matches!(
        encoded_len_limited(&"x".repeat(1024), 64),
        Err(EncodingError::Limit)
    ));
}
