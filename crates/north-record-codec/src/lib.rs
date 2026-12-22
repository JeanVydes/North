//! Bounded JSON encoding and validation for SDK-owned runtime records.

use std::{
    cell::Cell,
    io::{self, Write},
};

use north_runtime::{StoreError, Stored};
use serde::{Serialize, de::DeserializeOwned};

/// Maximum encoded byte length for a native usage or stream-event record.
pub const MAX_BYTES: usize = 96 * 1024;
/// Maximum container nesting depth permitted in encoded records.
pub const MAX_DEPTH: usize = 64;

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

// Intercept each container before Serde recurses into children. Raw fragments
// would bypass this boundary; no persisted native StreamEvent needs one.
struct Depth<'a> {
    current: usize,
    exceeded: &'a Cell<bool>,
}

impl Depth<'_> {
    fn begin(&mut self, writer: &mut (impl Write + ?Sized), open: &[u8]) -> io::Result<()> {
        self.current = self
            .current
            .checked_add(1)
            .filter(|depth| *depth <= MAX_DEPTH)
            .ok_or_else(|| {
                self.exceeded.set(true);
                io::Error::other("record exceeds storage depth")
            })?;
        writer.write_all(open)
    }

    fn end(&mut self, writer: &mut (impl Write + ?Sized), close: &[u8]) -> io::Result<()> {
        self.current = self
            .current
            .checked_sub(1)
            .ok_or_else(|| io::Error::other("unbalanced storage record"))?;
        writer.write_all(close)
    }
}

impl serde_json::ser::Formatter for Depth<'_> {
    fn begin_array<W: Write + ?Sized>(&mut self, writer: &mut W) -> io::Result<()> {
        self.begin(writer, b"[")
    }

    fn end_array<W: Write + ?Sized>(&mut self, writer: &mut W) -> io::Result<()> {
        self.end(writer, b"]")
    }

    fn begin_object<W: Write + ?Sized>(&mut self, writer: &mut W) -> io::Result<()> {
        self.begin(writer, b"{")
    }

    fn end_object<W: Write + ?Sized>(&mut self, writer: &mut W) -> io::Result<()> {
        self.end(writer, b"}")
    }

    fn write_raw_fragment<W: Write + ?Sized>(&mut self, _: &mut W, _: &str) -> io::Result<()> {
        Err(io::Error::other("raw fragments cannot be depth checked"))
    }
}

/// Encodes `value` into bounded JSON bytes while enforcing [`MAX_BYTES`] and [`MAX_DEPTH`].
///
/// # Errors
/// Returns [`StoreError::Limit`] when the record exceeds byte or depth bounds,
/// or [`StoreError::Corrupt`] if serialization fails otherwise.
pub fn encode<T: Serialize, E>(value: &T) -> Stored<Vec<u8>, E> {
    let mut out = Bounded::default();
    let exceeded = Cell::new(false);
    let formatter = Depth {
        current: 0,
        exceeded: &exceeded,
    };
    value
        .serialize(&mut serde_json::Serializer::with_formatter(
            &mut out, formatter,
        ))
        .map_err(|_| {
            if out.exceeded || exceeded.get() {
                StoreError::Limit
            } else {
                StoreError::Corrupt
            }
        })?;
    Ok(out.bytes)
}

/// Decodes a non-empty JSON record bounded by [`MAX_BYTES`].
///
/// # Errors
/// Returns [`StoreError::Corrupt`] when bytes are empty, oversized, or invalid.
pub fn decode<T: DeserializeOwned, E>(bytes: &[u8]) -> Stored<T, E> {
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err(StoreError::Corrupt);
    }
    serde_json::from_slice(bytes).map_err(|_| StoreError::Corrupt)
}

/// The SDK represents `Finish` as a newtype payload of an internally tagged
/// enum. Store its native reason in a separate typed arm, avoiding the
/// internally tagged representation's restrictions on enum payloads.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Inference<T, F> {
    Event(T),
    Finish(F),
}

fn encode_event<E>(event: &norte_core::StreamEvent) -> Stored<Vec<u8>, E> {
    let record = match event {
        norte_core::StreamEvent::Finish(reason) => Inference::Finish(reason),
        event => Inference::Event(event),
    };
    encode(&record)
}

/// Decodes a persisted native [`norte_core::StreamEvent`] envelope.
///
/// # Errors
/// Returns [`StoreError::Corrupt`] when the payload is malformed or encodes
/// `Finish` inside the wrong arm.
pub fn decode_event<E>(bytes: &[u8]) -> Stored<norte_core::StreamEvent, E> {
    Ok(match decode(bytes)? {
        Inference::Event(norte_core::StreamEvent::Finish(_)) => return Err(StoreError::Corrupt),
        Inference::Event(event) => event,
        Inference::Finish(reason) => norte_core::StreamEvent::Finish(reason),
    })
}

fn validate_event<E>(
    event: &norte_core::StreamEvent,
) -> Stored<(norte_core::StreamEvent, Vec<u8>), E> {
    let bytes = encode_event(event)?;
    let decoded = decode_event::<E>(&bytes)?;
    if &decoded != event {
        return Err(StoreError::Corrupt);
    }
    Ok((decoded, bytes))
}

/// Validates round-trip fidelity of `event` and returns its bounded encoded bytes.
///
/// # Errors
/// Returns [`StoreError::Limit`] when bounds are exceeded, or
/// [`StoreError::Corrupt`] if the round-trip does not match the input event.
pub fn prepare_event<E>(event: &norte_core::StreamEvent) -> Stored<Vec<u8>, E> {
    let (_, bytes) = validate_event(event)?;
    Ok(bytes)
}

/// Validates round-trip fidelity of `event`, returning the decoded value and its byte length.
///
/// # Errors
/// Returns [`StoreError::Limit`] when bounds are exceeded, or
/// [`StoreError::Corrupt`] if the round-trip does not match the input event.
pub fn normalize_event<E>(
    event: &norte_core::StreamEvent,
) -> Stored<(norte_core::StreamEvent, usize), E> {
    let (decoded, bytes) = validate_event(event)?;
    Ok((decoded, bytes.len()))
}
