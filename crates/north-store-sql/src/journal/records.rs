//! Independently addressed records. Hashes locate keys, never prove equality.
use super::{
    Error, Result, Session,
    data::{Header, MAX, Operation},
    invalid,
};
use raep_core::OperationKey;
use raep_ports::{JournalEntry, PendingExecution};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const CHUNK: usize = 65_536;
pub(super) const LIMIT: usize = 8_388_608;
pub(super) type Id = [u8; 32];
pub(super) type Records = BTreeMap<Id, Vec<u8>>;
pub(super) type Keys = BTreeSet<Id>;

#[derive(Serialize, Deserialize)]
enum Record {
    Header(Header),
    Event(Box<JournalEntry>),
    Operation(Operation),
    Run(PendingExecution),
}

fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|_| invalid("invalid journal record"))
}

pub(super) fn key_id(key: &OperationKey) -> Result<Id> {
    Ok(Sha256::digest(encode(key)?).into())
}

impl Record {
    fn id(&self) -> Result<Id> {
        let mut digest = Sha256::new();
        match self {
            Self::Header(_) => digest.update(b"header"),
            Self::Event(entry) => {
                digest.update(b"event");
                digest.update(entry.sequence().to_be_bytes());
            }
            Self::Operation(op) => {
                digest.update(b"operation");
                digest.update(key_id(&op.key)?);
            }
            Self::Run(run) => {
                digest.update(b"run");
                digest.update(run.execution_id.as_str().as_bytes());
            }
        }
        Ok(digest.finalize().into())
    }
}

pub(super) fn decode(
    namespace: &super::Namespace,
    resource: &str,
    records: &Records,
) -> Result<Session> {
    let mut session = Session::new(namespace, resource);
    let mut header = false;
    let mut entries = BTreeMap::new();
    for (id, payload) in records {
        let record: Record =
            serde_json::from_slice(payload).map_err(|_| invalid("unreadable protocol state"))?;
        if record.id()? != *id {
            return Err(invalid("record identity mismatch"));
        }
        match record {
            Record::Header(h) => {
                header = true;
                session.header = h;
            }
            Record::Operation(op) => {
                op.validate()?;
                session.operations.insert(op.key.clone(), op);
            }
            Record::Run(run) => {
                session.runs.insert(run.execution_id.clone(), run);
            }
            Record::Event(entry) => {
                entries.insert(entry.sequence(), *entry);
            }
        }
    }
    if !header || session.header.resource != resource || &session.header.namespace != namespace {
        return Err(invalid("unbound session"));
    }
    if entries.len() > MAX
        || session.operations.len() > MAX
        || session.runs.len() > MAX
        || session.header.interactions.unresolved_count() > MAX
        || session.runs.values().any(|run| {
            session
                .operations
                .get(&run.key)
                .is_none_or(|op| !op.tracks(run))
        })
        || session.header.lease.as_ref().is_some_and(|held| {
            held.resource != resource || held.fencing_token != session.header.fence
        })
        || (session.header.retired
            && (!entries.is_empty() || !session.operations.is_empty() || !session.runs.is_empty()))
    {
        return Err(invalid("invalid journal projection"));
    }
    let mut sequence = session.header.high;
    for (_, entry) in entries.into_iter().rev() {
        entry.validate()?;
        if entry.stream() != &session.header.stream
            || entry.session().as_str() != resource
            || entry.sequence() != sequence
        {
            return Err(invalid("invalid retained suffix"));
        }
        sequence = sequence
            .checked_sub(1)
            .ok_or_else(|| invalid("sequence underflow"))?;
        session.entries.push_front(entry);
    }
    if session.header.high > 0 && session.entries.is_empty() {
        return Err(invalid("missing retained tail"));
    }
    Ok(session)
}

impl super::Namespace {
    pub(super) fn resource_id(&self, resource: &str) -> Result<Id> {
        Ok(Sha256::digest(encode(&(self, resource))?).into())
    }
    pub(super) fn binding(&self, key: &OperationKey) -> Result<Id> {
        Ok(Sha256::digest(encode(&(self, key))?).into())
    }
}

pub(super) fn keys(session: &Session) -> Result<Keys> {
    let keys: Keys = session
        .operations
        .keys()
        .map(|k| session.header.namespace.binding(k))
        .collect::<Result<_>>()?;
    if keys.len() != session.operations.len() {
        return Err(invalid("operation identity collision"));
    }
    Ok(keys)
}

// The daemon uses the official one-MiB frame cap. A response cannot exceed
// its enclosing frame. A settled key (at most five escaped 128-scalar IDs),
// fingerprint, timestamp and enum tags fit in the additional 16 KiB.
// Each tracked run reserves two 4 KiB cursors at worst-case JSON escaping
// plus 16 KiB for its bounded IDs, contract and non-terminal lifecycle.
const FRAME: usize = 1_048_576;
const RECEIPT: usize = FRAME + 16_384;
const RUN: usize = 65_536;
const FIXED: usize = 4_194_304;

fn charge(record: &Record, actual: usize) -> Result<usize> {
    let cap = Error::Capacity { max: FIXED };
    match record {
        Record::Header(header) => {
            // Independent of the current lease: two 4096-byte strings can
            // expand 6x. Include namespace, session, stream and numeric fields.
            let limit = 98_304usize
                .checked_add(encode(&header.interactions)?.len())
                .ok_or(cap.clone())?;
            if actual > limit {
                return Err(cap);
            }
            Ok(limit)
        }
        Record::Operation(op) if op.unresolved() => Ok(actual.max(RECEIPT + RUN)),
        Record::Operation(_) if actual > RECEIPT => Err(cap),
        Record::Run(_) if actual > RUN => Err(cap),
        Record::Run(_) => Ok(RUN),
        _ => Ok(actual),
    }
}

pub(super) fn encode_session(session: Session) -> Result<Records> {
    let mut records = Records::new();
    let mut remaining = FIXED;
    let fixed = std::iter::once(Record::Header(session.header))
        .chain(session.operations.into_values().map(Record::Operation))
        .chain(session.runs.into_values().map(Record::Run));
    for record in fixed {
        let payload = encode(&record)?;
        remaining = remaining
            .checked_sub(charge(&record, payload.len())?)
            .ok_or(Error::Capacity { max: FIXED })?;
        insert(&mut records, &record, payload)?;
    }
    let mut remaining = 4_194_304usize;
    // Evict only the oldest replay entries, never unresolved work or the newest event.
    for (index, entry) in session.entries.into_iter().rev().enumerate() {
        let record = Record::Event(Box::new(entry));
        let payload = encode(&record)?;
        let Some(left) = remaining.checked_sub(payload.len()) else {
            if index == 0 {
                return Err(Error::Capacity { max: 4_194_304 });
            }
            break;
        };
        remaining = left;
        insert(&mut records, &record, payload)?;
    }
    Ok(records)
}

fn insert(records: &mut Records, record: &Record, payload: Vec<u8>) -> Result<()> {
    if records.insert(record.id()?, payload).is_some() {
        return Err(invalid("duplicate journal record"));
    }
    Ok(())
}
