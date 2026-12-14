//! Codec for one retained RAEP event in the isolated journal fixture.
//!
//! The journal owns the original BLOB until eviction. Read it in place; never
//! reconstruct a retained event from a host observation or write a projection.
//! The enclosing transaction must separately validate the lease, operation,
//! committed cursor transition, continuity and aggregate retention limits.

use super::ResultOf;
use raep_ports::{DurableStorageError, JournalEntry};
use raep_types::{Sequence, SessionId, StreamId};
use std::io::{self, Write};

// Leave 32 KiB below the 131_072-byte SQLite length ceiling for the record
// header, keys and other columns. This is a per-BLOB budget, not proof that an
// arbitrary row fits: the schema must also bound the combined record and indexes.
const ENTRY_BYTES: usize = 96 * 1024;

struct EntryWriter(Vec<u8>);

impl Write for EntryWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let required = self
            .0
            .len()
            .checked_add(bytes.len())
            .filter(|n| *n <= ENTRY_BYTES)
            .ok_or(io::ErrorKind::FileTooLarge)?;
        if required > self.0.capacity() {
            let capacity = required.next_power_of_two().min(ENTRY_BYTES);
            let extra = capacity
                .checked_sub(self.0.len())
                .ok_or(io::ErrorKind::InvalidData)?;
            self.0
                .try_reserve_exact(extra)
                .map_err(|_| io::ErrorKind::OutOfMemory)?;
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn invalid_entry() -> DurableStorageError {
    super::invalid("invalid retained event")
}

/// Validate before serialization and bound the actual escaped bytes as written.
/// Never propagate diagnostics carrying a field value, body or identifier.
pub(super) fn encode_entry(entry: &JournalEntry) -> ResultOf<Vec<u8>> {
    entry.validate().map_err(|_| invalid_entry())?;
    let mut writer = EntryWriter(Vec::new());
    serde_json::to_writer(&mut writer, entry).map_err(|error| match error.io_error_kind() {
        Some(io::ErrorKind::FileTooLarge) => DurableStorageError::Capacity { max: ENTRY_BYTES },
        Some(io::ErrorKind::OutOfMemory) => {
            DurableStorageError::Backend("cannot allocate event".into())
        }
        _ => invalid_entry(),
    })?;
    Ok(writer.0)
}

/// The expected coordinates come from the fenced read, never from this BLOB.
pub(super) fn decode_entry(
    bytes: &[u8],
    session: &SessionId,
    stream: &StreamId,
    sequence: Sequence,
) -> ResultOf<JournalEntry> {
    if bytes.len() > ENTRY_BYTES {
        return Err(invalid_entry());
    }
    let entry: JournalEntry = serde_json::from_slice(bytes).map_err(|_| invalid_entry())?;
    entry.validate().map_err(|_| invalid_entry())?;
    if entry.session() != session || entry.stream() != stream || entry.sequence() != sequence.get()
    {
        return Err(invalid_entry());
    }
    Ok(entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use raep_ports::ObservationCursor;
    use raep_types::{
        Envelope, Event, EventPosition, ExecutionId, FrameId, MessageEvent, MessageId, Observed,
        PartDelta, StreamPosition,
    };
    use rusqlite::{Connection, limits::Limit};

    type Check = Result<(), Box<dyn std::error::Error>>;

    fn fragment(text: String) -> ResultOf<JournalEntry> {
        let metadata = EventPosition {
            session: SessionId::generate(),
            position: StreamPosition {
                stream: StreamId::generate(),
                sequence: Sequence::MAX,
            },
            request: Some(FrameId::generate()),
        };
        let event = Event::Message(Observed {
            execution: ExecutionId::generate(),
            value: MessageEvent::PartDelta(PartDelta {
                message: MessageId::generate(),
                index: 0,
                offset: 6,
                text,
            }),
        });
        Ok(JournalEntry {
            envelope: Envelope::new(FrameId::generate(), 123, metadata, event),
            operation: None,
            cursor: Some(
                ObservationCursor::new("host:3:bytes:10".to_owned())
                    .map_err(|_| invalid_entry())?,
            ),
        })
    }

    fn round_trip(entry: &JournalEntry, bytes: &[u8]) -> Check {
        let db = Connection::open_in_memory()?;
        db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 131_072)?;
        db.execute_batch("CREATE TABLE fixture (event BLOB NOT NULL, other BLOB NOT NULL) STRICT")?;
        db.execute("INSERT INTO fixture VALUES (?1, zeroblob(32700))", [bytes])?;
        let stored: Vec<u8> = db.query_row("SELECT event FROM fixture", [], |row| row.get(0))?;
        assert_eq!(stored, bytes);
        let decoded = decode_entry(&stored, entry.session(), entry.stream(), Sequence::MAX)?;
        assert_eq!(&decoded, entry);
        Ok(())
    }

    #[test]
    fn exact_utf8_event_with_cursor() -> Check {
        let entry = fragment("🧭".into())?;
        round_trip(&entry, &encode_entry(&entry)?)
    }

    #[test]
    fn encoded_size_at_limit_and_one_byte_over() -> Check {
        let overhead = encode_entry(&fragment(String::new())?)?.len();
        let available = ENTRY_BYTES
            .checked_sub(overhead)
            .ok_or("fixture too large")?;
        // Each NUL costs six bytes in JSON; the pre-encoding text is much smaller.
        let mut text = "\0".repeat(available / 6);
        text.push_str(&"a".repeat(available % 6));
        let entry = fragment(text.clone())?;
        let mut bytes = encode_entry(&entry)?;
        assert_eq!(bytes.len(), ENTRY_BYTES);
        round_trip(&entry, &bytes)?;
        bytes.push(b' ');
        assert_eq!(
            decode_entry(&bytes, entry.session(), entry.stream(), Sequence::MAX),
            Err(invalid_entry())
        );
        text.push('a');
        assert_eq!(
            encode_entry(&fragment(text)?),
            Err(DurableStorageError::Capacity { max: ENTRY_BYTES })
        );
        Ok(())
    }

    #[test]
    fn wrong_coordinates_bad_cursor_and_projection_fail_closed() -> Check {
        let mut entry = fragment("private".into())?;
        let bytes = encode_entry(&entry)?;
        let session = entry.session();
        let stream = entry.stream();
        for result in [
            decode_entry(&bytes, &SessionId::generate(), stream, Sequence::MAX),
            decode_entry(&bytes, session, &StreamId::generate(), Sequence::MAX),
            decode_entry(&bytes, session, stream, Sequence::MIN),
            decode_entry(
                br#"{"private":"sensitive"}"#,
                session,
                stream,
                Sequence::MAX,
            ),
        ] {
            assert_eq!(result, Err(invalid_entry()));
        }
        entry.cursor = None;
        assert_eq!(encode_entry(&entry), Err(invalid_entry()));
        let malformed = serde_json::to_vec(&entry)?;
        assert_eq!(
            decode_entry(&malformed, entry.session(), entry.stream(), Sequence::MAX),
            Err(invalid_entry())
        );
        entry.envelope = entry.envelope.withheld();
        assert_eq!(encode_entry(&entry), Err(invalid_entry()));
        let withheld = serde_json::to_vec(&entry)?;
        assert_eq!(
            decode_entry(&withheld, entry.session(), entry.stream(), Sequence::MAX),
            Err(invalid_entry())
        );
        Ok(())
    }
}
