//! Fenced event mutations for an initialized stream, shared by append and
//! combined receipt settlement. Advance execution and interaction projections
//! in the caller’s transaction; never nest writes.

use super::{DurableStorageError, Journal, ResultOf, codec, invalid, sql};
use raep_ports::JournalEntry;
use raep_types::{Sequence, SessionId, StreamId};
use rusqlite::{Connection, params};

pub(super) mod pending;
mod tests;

// Fixture maxima, independent of smaller per-call limits. The stored BLOB
// includes operation key and checkpoint. Recovery counts RAEP envelopes.
const MAX_EVENTS: usize = 1024;
const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(super) struct Retention {
    pub(super) count: usize,
    pub(super) bytes: usize,
}

impl Retention {
    pub(super) const FULL: Self = Self {
        count: MAX_EVENTS,
        bytes: MAX_BYTES,
    };
}

pub(super) struct Tail {
    pub(super) stream: StreamId,
    pub(super) high_water: u64,
    pub(super) entries: Vec<JournalEntry>,
}

impl Journal {
    pub(super) fn append(
        &self,
        entry: &JournalEntry,
        token: u64,
        limits: Retention,
    ) -> ResultOf<()> {
        self.fenced(entry.session(), token, |tx| {
            append(tx, self.key(entry.session()), entry, limits)
        })
    }

    pub(super) fn tail(&self, id: &SessionId, token: u64, limits: Retention) -> ResultOf<Tail> {
        self.fenced(id, token, |tx| tail(tx, self.key(id), limits))
    }
}

fn position(bytes: &[u8]) -> ResultOf<u64> {
    Ok(u64::from_be_bytes(
        bytes
            .try_into()
            .map_err(|_| invalid("invalid journal sequence"))?,
    ))
}

fn head(tx: &Connection, key: [&str; 3]) -> ResultOf<(StreamId, u64)> {
    let (stream, high): (Option<String>, Vec<u8>) = tx
        .query_row(
            "SELECT stream,high_water FROM resources WHERE principal=? AND scope=? AND session=?",
            key,
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| sql(&e))?;
    let stream = StreamId::new(stream.ok_or_else(|| invalid("uninitialized stream"))?)
        .map_err(|_| invalid("invalid stream"))?;
    Ok((stream, position(&high)?))
}

/// Read at most `MAX_EVENTS` + one discriminator. Verify the complete retained
/// interval before trimming so an append cannot hide an existing hole.
fn window(tx: &Connection, key: [&str; 3], high: u64) -> ResultOf<Vec<usize>> {
    let mut stmt = tx
        .prepare(
            "SELECT sequence,length(entry) FROM journal_events
         WHERE principal=? AND scope=? AND session=? ORDER BY sequence DESC",
        )
        .map_err(|e| sql(&e))?;
    let mut rows = stmt.query(key).map_err(|e| sql(&e))?;
    let mut sizes = Vec::new();
    let mut expected = high;
    let mut remaining = MAX_BYTES;
    while let Some(row) = rows.next().map_err(|e| sql(&e))? {
        let bytes = row
            .get_ref(0)
            .map_err(|e| sql(&e))?
            .as_blob()
            .map_err(|_| invalid("invalid sequence"))?;
        if sizes.len() >= MAX_EVENTS || position(bytes)? != expected {
            return Err(invalid("invalid retained suffix"));
        }
        expected = expected
            .checked_sub(1)
            .ok_or_else(|| invalid("sequence at origin"))?;
        let len = usize::try_from(row.get::<_, i64>(1).map_err(|e| sql(&e))?)
            .map_err(|_| invalid("invalid entry size"))?;
        remaining = remaining
            .checked_sub(len)
            .ok_or_else(|| invalid("oversized retained suffix"))?;
        sizes.push(len);
    }
    if high != 0 && sizes.is_empty() {
        return Err(invalid("missing retained suffix"));
    }
    Ok(sizes)
}

fn cutoff(sizes: Vec<usize>, sequence: u64, encoded: usize, limits: Retention) -> ResultOf<u64> {
    if limits.count == 0 {
        return Err(DurableStorageError::Capacity { max: 0 });
    }
    let bytes = limits.bytes.min(MAX_BYTES);
    let mut remaining = bytes
        .checked_sub(encoded)
        .ok_or(DurableStorageError::Capacity { max: bytes })?;
    let mut first = sequence;
    for (index, size) in sizes.into_iter().enumerate() {
        if index
            .checked_add(1)
            .is_none_or(|n| n >= limits.count.min(MAX_EVENTS))
        {
            break;
        }
        let Some(left) = remaining.checked_sub(size) else {
            break;
        };
        remaining = left;
        first = first
            .checked_sub(1)
            .ok_or_else(|| invalid("invalid retained range"))?;
    }
    Ok(first)
}

pub(super) fn append(
    tx: &Connection,
    key: [&str; 3],
    entry: &JournalEntry,
    limits: Retention,
) -> ResultOf<()> {
    let (stream, high) = head(tx, key)?;
    let [_, _, id] = key;
    if entry.session().as_str() != id || entry.stream() != &stream {
        return Err(invalid("wrong event coordinates"));
    }
    let expected = high
        .checked_add(1)
        .ok_or_else(|| invalid("journal sequence exhausted"))?;
    if entry.sequence() != expected {
        return Err(DurableStorageError::NonContiguous {
            expected,
            sequence: entry.sequence(),
        });
    }
    let encoded = codec::encode_entry(entry)?;
    let first = cutoff(window(tx, key, high)?, expected, encoded.len(), limits)?;
    pending::advance(tx, key, entry)?;
    super::interactions::observe(
        tx,
        key,
        &entry.envelope.message,
        super::receipts::MAX_OPERATIONS,
    )?;
    persist(tx, key, first, expected, &encoded)
}

fn persist(
    tx: &Connection,
    key: [&str; 3],
    first: u64,
    expected: u64,
    encoded: &[u8],
) -> ResultOf<()> {
    let [p, s, id] = key;
    tx.execute(
        "DELETE FROM journal_events WHERE principal=? AND scope=? AND session=? AND sequence<?",
        params![p, s, id, first.to_be_bytes().as_slice()],
    )
    .map_err(|e| sql(&e))?;
    let next = expected.to_be_bytes();
    tx.execute(
        "INSERT INTO journal_events(principal,scope,session,sequence,entry) VALUES(?,?,?,?,?)",
        params![p, s, id, next.as_slice(), encoded],
    )
    .map_err(|e| sql(&e))?;
    tx.execute(
        "UPDATE resources SET high_water=? WHERE principal=? AND scope=? AND session=?",
        params![next.as_slice(), p, s, id],
    )
    .map_err(|e| sql(&e))?;
    Ok(())
}

pub(super) fn tail(tx: &Connection, key: [&str; 3], limits: Retention) -> ResultOf<Tail> {
    if limits.count == 0 || limits.bytes == 0 {
        return Err(DurableStorageError::RecoveryLimit { max: 0 });
    }
    let (stream, high_water) = head(tx, key)?;
    let [_, _, id] = key;
    let session = super::session(id)?;
    let count = window(tx, key, high_water)?.len().min(limits.count);
    let mut stmt = tx
        .prepare(
            "SELECT entry FROM journal_events
        WHERE principal=? AND scope=? AND session=? ORDER BY sequence DESC",
        )
        .map_err(|e| sql(&e))?;
    let mut rows = stmt.query(key).map_err(|e| sql(&e))?;
    let mut entries = Vec::with_capacity(count);
    let mut remaining = limits.bytes.min(MAX_BYTES);
    let mut next = high_water;
    while entries.len() < count {
        let entry = read_next(&mut rows, &session, &stream, next)?;
        let len = codec::encode_record(&entry.envelope)?.len();
        let Some(left) = remaining.checked_sub(len) else {
            if entries.is_empty() {
                return Err(DurableStorageError::RecoveryLimit { max: limits.bytes });
            }
            break;
        };
        entries.push(entry);
        remaining = left;
        next = next
            .checked_sub(1)
            .ok_or_else(|| invalid("invalid retained position"))?;
    }
    entries.reverse();
    Ok(Tail {
        stream,
        high_water,
        entries,
    })
}

fn read_next(
    rows: &mut rusqlite::Rows<'_>,
    session: &SessionId,
    stream: &StreamId,
    next: u64,
) -> ResultOf<JournalEntry> {
    let row = rows
        .next()
        .map_err(|e| sql(&e))?
        .ok_or_else(|| invalid("missing retained entry"))?;
    let bytes = row
        .get_ref(0)
        .map_err(|e| sql(&e))?
        .as_blob()
        .map_err(|_| invalid("invalid event blob"))?;
    let sequence = Sequence::new(next).ok_or_else(|| invalid("invalid retained position"))?;
    codec::decode_entry(bytes, session, stream, sequence)
}
