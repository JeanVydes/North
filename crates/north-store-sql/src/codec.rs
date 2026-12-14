//! Bounded typed relational records. The SDK owns the serialized event shape.
use std::io::{self, Write};

use north_runtime::StoreError;
use serde::{Serialize, de::DeserializeOwned};

use super::ResultOf;

/// Maximum encoded byte length for a native usage or event record.
const MAX_BYTES: usize = 96 * 1024;

#[derive(Default)]
struct Bounded {
    bytes: Vec<u8>,
    exceeded: bool,
}

impl Write for Bounded {
    fn write(&mut self, part: &[u8]) -> io::Result<usize> {
        if part.len() > MAX_BYTES.saturating_sub(self.bytes.len()) {
            self.exceeded = true;
            return Err(io::Error::other("record exceeds storage bound"));
        }
        self.bytes.extend_from_slice(part);
        Ok(part.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn encode<T: Serialize>(value: &T) -> ResultOf<Vec<u8>> {
    let mut out = Bounded::default();
    serde_json::to_writer(&mut out, value).map_err(|_| {
        if out.exceeded {
            StoreError::Limit
        } else {
            StoreError::Corrupt
        }
    })?;
    Ok(out.bytes)
}

pub(super) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> ResultOf<T> {
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err(StoreError::Corrupt);
    }
    serde_json::from_slice(bytes).map_err(|_| StoreError::Corrupt)
}

/// The SDK represents Finish as a newtype payload of an internally tagged
/// enum. Store its native reason in a separate typed arm, avoiding the
/// internally tagged representation's restrictions on enum payloads.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Inference<T, F> {
    Event(T),
    Finish(F),
}

pub(super) fn encode_event(event: &norte_core::StreamEvent) -> ResultOf<Vec<u8>> {
    let record = match event {
        norte_core::StreamEvent::Finish(reason) => Inference::Finish(reason),
        event => Inference::Event(event),
    };
    encode(&record)
}

pub(super) fn decode_event(bytes: &[u8]) -> ResultOf<norte_core::StreamEvent> {
    Ok(match decode(bytes)? {
        Inference::Event(norte_core::StreamEvent::Finish(_)) => return Err(StoreError::Corrupt),
        Inference::Event(event) => event,
        Inference::Finish(reason) => norte_core::StreamEvent::Finish(reason),
    })
}
