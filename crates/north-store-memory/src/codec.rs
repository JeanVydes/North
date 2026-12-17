//! Bounded normalization of SDK-owned payloads before retaining them in memory.
use std::{
    cell::Cell,
    io::{self, Write},
};

use north_runtime::{Change, State, StoreError};
use serde::{Serialize, de::DeserializeOwned};

use super::{Record, ResultOf};

const MAX_NATIVE_EVENTS: usize = 256;
const MAX_NATIVE_BYTES_PER_EXECUTION: usize = 256 * 1024;

const MAX_BYTES: usize = 96 * 1024;
const MAX_DEPTH: usize = 64;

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

fn encode<T: Serialize>(value: &T) -> ResultOf<Vec<u8>> {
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

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> ResultOf<T> {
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

fn encode_event(event: &norte_core::StreamEvent) -> ResultOf<Vec<u8>> {
    let record = match event {
        norte_core::StreamEvent::Finish(reason) => Inference::Finish(reason),
        event => Inference::Event(event),
    };
    encode(&record)
}

fn decode_event(bytes: &[u8]) -> ResultOf<norte_core::StreamEvent> {
    Ok(match decode(bytes)? {
        Inference::Event(norte_core::StreamEvent::Finish(_)) => return Err(StoreError::Corrupt),
        Inference::Event(event) => event,
        Inference::Finish(reason) => norte_core::StreamEvent::Finish(reason),
    })
}

pub(super) fn normalize(
    event: &norte_core::StreamEvent,
) -> ResultOf<(norte_core::StreamEvent, usize)> {
    let bytes = encode_event(event)?;
    let decoded = decode_event(&bytes)?;
    if &decoded != event {
        return Err(StoreError::Corrupt);
    }
    Ok((decoded, bytes.len()))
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
