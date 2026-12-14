//! The input remains attached to its original session until definitive settlement.
use super::super::{ResultOf, codec, invalid, sql};

use raep_ports::{OperationIntent, OperationReservation, PendingSubmission};
use raep_types::{CapabilitySet, Message, ResourceRef, SessionId};
use rusqlite::{Connection, params, types::ValueRef};

pub(super) fn insert(
    tx: &Connection,
    [principal, scope]: [&str; 2],
    key: &[u8],
    request: &OperationReservation,
    input: &Message,
    negotiated: &CapabilitySet,
) -> ResultOf<()> {
    check_session(&request.key, &request.session)?;
    // Bound both upstream values before cloning into the typed record.
    // Its serialized size can exceed the text length due to escaping.
    drop(codec::encode_record(&(input, negotiated))?);
    let pending = PendingSubmission {
        key: request.key.clone(),
        fingerprint: request.fingerprint.clone(),
        input: input.clone(),
        negotiated: negotiated.clone(),
    };
    let bytes = codec::encode_record(&pending)?;
    tx.execute(
        "INSERT INTO prepared_submissions(principal,scope,op_key,input) VALUES(?,?,?,?)",
        params![principal, scope, key, bytes],
    )
    .map_err(|e| sql(&e))?;
    Ok(())
}

fn check_session(key: &raep_core::OperationKey, session: &SessionId) -> ResultOf<()> {
    if !matches!(key.resource(), ResourceRef::Session(id) if id == session) {
        return Err(invalid("unbound submission"));
    }
    Ok(())
}

fn decode(input: ValueRef<'_>) -> ResultOf<PendingSubmission> {
    codec::decode_record(
        input
            .as_blob()
            .map_err(|_| invalid("missing prepared submission"))?,
    )
}

pub(super) fn checked(
    input: ValueRef<'_>,
    session: &SessionId,
    key: &raep_core::OperationKey,
    fingerprint: &raep_core::Fingerprint,
) -> ResultOf<PendingSubmission> {
    let pending = decode(input)?;
    check_session(&pending.key, session)?;
    if &pending.key != key || &pending.fingerprint != fingerprint {
        return Err(invalid("prepared identity mismatch"));
    }
    Ok(pending)
}

pub(super) fn matches(input: ValueRef<'_>, request: &OperationReservation) -> ResultOf<bool> {
    if let OperationIntent::Submission {
        input: expected, ..
    } = &request.intent
    {
        let pending = checked(input, &request.session, &request.key, &request.fingerprint)?;
        Ok(&pending.input == expected.as_ref())
    } else if input == ValueRef::Null {
        Ok(true)
    } else {
        Err(invalid("unexpected input for command"))
    }
}

pub(super) fn count(tx: &Connection, key: [&str; 3]) -> ResultOf<usize> {
    let count: i64 = tx
        .query_row(
            "SELECT count(*) FROM operations WHERE principal=? AND scope=? AND session=?
         AND kind='submission' AND state!='terminal'",
            key,
            |row| row.get(0),
        )
        .map_err(|e| sql(&e))?;
    usize::try_from(count).map_err(|_| invalid("invalid prepared count"))
}

pub(super) fn load(
    tx: &Connection,
    key: [&str; 3],
    count: usize,
) -> ResultOf<Vec<PendingSubmission>> {
    let mut query = tx
        .prepare(
            "SELECT o.op_key,o.fingerprint,p.input FROM operations o
         LEFT JOIN prepared_submissions p USING(principal,scope,op_key)
         WHERE o.principal=? AND o.scope=? AND o.session=? AND o.kind='submission'
         AND o.state!='terminal' ORDER BY o.op_key",
        )
        .map_err(|e| sql(&e))?;
    let mut rows = query.query(key).map_err(|e| sql(&e))?;
    let mut result = Vec::with_capacity(count);
    let [_, _, session] = key;
    let session = SessionId::new(session).map_err(|_| invalid("invalid owning session"))?;
    while let Some(row) = rows.next().map_err(|e| sql(&e))? {
        let pending = decode(row.get_ref(2).map_err(|e| sql(&e))?)?;
        check_session(&pending.key, &session)?;
        let indexed_key = row.get_ref(0).map_err(|e| sql(&e))?;
        let fingerprint = row.get_ref(1).map_err(|e| sql(&e))?;
        if indexed_key != ValueRef::Blob(&codec::encode_record(&pending.key)?)
            || fingerprint != ValueRef::Blob(pending.fingerprint.as_bytes())
        {
            return Err(invalid("prepared record differs from index"));
        }
        result.push(pending);
    }
    Ok(result)
}
