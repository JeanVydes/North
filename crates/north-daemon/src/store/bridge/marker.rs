//! One-use proof scoped to a structural Submit key; independent of receipt expiry.
use north_runtime::{ExecutionId, Fingerprint, RequestKey, StoreError};
use raep_ports::{DurableStorageError, InvocationContext};
use raep_types::{InvocationId, StreamId};
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::{integrity, storage};
use crate::store::{ResultOf, sql};

const MAX_MARKERS: usize = 128;

pub(super) struct Commitment {
    invocation: InvocationId,
    raep_fingerprint: [u8; 32],
    pub(super) request: RequestKey,
    pub(super) fingerprint: Fingerprint,
    binding: [u8; 32],
}

impl Commitment {
    pub(super) fn new(
        ctx: &InvocationContext,
        binding: &[u8; 32],
    ) -> Result<Self, DurableStorageError> {
        let (request, fingerprint) =
            crate::wire::identity(ctx, binding).map_err(|_| integrity())?;
        Ok(Self {
            invocation: ctx.invocation().clone(),
            raep_fingerprint: *ctx.fingerprint().as_bytes(),
            request,
            fingerprint,
            binding: *binding,
        })
    }
}

#[derive(Eq, PartialEq)]
pub(super) struct Lease {
    holder: String, // durable journal adapter's validated opaque holder
    pub(super) token: i64,
}

pub(super) fn live_lease(
    db: &Connection,
    [p, s, id]: [&str; 3],
    stream: &StreamId,
) -> Result<Lease, DurableStorageError> {
    db.query_row(
        "SELECT r.holder,r.token FROM resources r JOIN clock c ON c.slot=1
         WHERE r.principal=? AND r.scope=? AND r.session=? AND r.stream=?
           AND r.deadline>c.millis AND c.last_token>=coalesce((SELECT max(token) FROM resources),0)",
        params![p,s,id,stream.as_str()],
        |r| Ok(Lease {holder:r.get(0)?,token:r.get(1)?}),
    ).optional().map_err(|_| storage())?.ok_or_else(integrity)
}

pub(super) enum Phase {
    Fresh,
    Sealed,
    Consumed(ExecutionId),
}

pub(super) struct Record {
    pub(super) phase: Phase,
    pub(super) lease: Lease,
    pub(super) generation: i64,
}

const READ: &str = "SELECT raep_fingerprint,request,fingerprint,binding,generation,holder,token,phase,execution
                    FROM bridge_markers WHERE principal=? AND scope=? AND session=? AND invocation=?";

fn phase(row: &Row<'_>) -> Result<Phase, DurableStorageError> {
    let name: String = row.get(7).map_err(|_| integrity())?;
    let execution: Option<String> = row.get(8).map_err(|_| integrity())?;
    match (name.as_str(), execution) {
        ("fresh", None) => Ok(Phase::Fresh),
        ("sealed", None) => Ok(Phase::Sealed),
        ("consumed", Some(execution)) => Ok(Phase::Consumed(
            ExecutionId::new(execution).map_err(|_| integrity())?,
        )),
        _ => Err(integrity()),
    }
}

fn indexed(row: &Row<'_>, exact: &Commitment) -> Result<Record, DurableStorageError> {
    let fp: Vec<u8> = row.get(0).map_err(|_| integrity())?;
    let request: String = row.get(1).map_err(|_| integrity())?;
    let host_fp: String = row.get(2).map_err(|_| integrity())?;
    let binding: Vec<u8> = row.get(3).map_err(|_| integrity())?;
    if fp != exact.raep_fingerprint
        || request != exact.request.as_str()
        || host_fp != exact.fingerprint.as_str()
        || binding != exact.binding
    {
        return Err(integrity());
    }
    Ok(Record {
        phase: phase(row)?,
        generation: row.get(4).map_err(|_| integrity())?,
        lease: Lease {
            holder: row.get(5).map_err(|_| integrity())?,
            token: row.get(6).map_err(|_| integrity())?,
        },
    })
}

fn find(
    db: &Connection,
    [p, s, id]: [&str; 3],
    exact: &Commitment,
) -> Result<Option<Record>, DurableStorageError> {
    let mut query = db.prepare(READ).map_err(|_| storage())?;
    let mut rows = query
        .query(params![p, s, id, exact.invocation.as_str()])
        .map_err(|_| storage())?;
    rows.next()
        .map_err(|_| storage())?
        .map(|r| indexed(r, exact))
        .transpose()
}

pub(super) fn read(
    db: &Connection,
    coords: [&str; 3],
    exact: &Commitment,
) -> Result<Record, DurableStorageError> {
    find(db, coords, exact)?.ok_or_else(integrity)
}

fn bound(db: &Connection, coords: [&str; 3]) -> Result<usize, DurableStorageError> {
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM bridge_markers WHERE principal=? AND scope=? AND session=?",
            coords,
            |r| r.get(0),
        )
        .map_err(|_| storage())?;
    let count = usize::try_from(count).map_err(|_| integrity())?;
    if count > MAX_MARKERS {
        return Err(integrity());
    }
    Ok(count)
}

pub(super) fn reserve(
    db: &Connection,
    coords: [&str; 3],
    exact: &Commitment,
    lease: &Lease,
    generation: i64,
) -> Result<(), DurableStorageError> {
    if let Some(previous) = find(db, coords, exact)? {
        // Only excluded absence may reconstruct a negative receipt after expiry.
        // A missing receipt for an already consumed effect must not replay as a new admission.
        return match previous.phase {
            Phase::Sealed => Ok(()),
            Phase::Fresh | Phase::Consumed(_) => Err(integrity()),
        };
    }
    if bound(db, coords)? == MAX_MARKERS {
        return Err(DurableStorageError::Capacity { max: MAX_MARKERS });
    }
    let [p, s, id] = coords;
    db.execute(
        "INSERT INTO bridge_markers VALUES(?,?,?,?,?,?,?,?,?,?,?,'fresh',NULL)",
        params![
            p,
            s,
            id,
            exact.invocation.as_str(),
            exact.raep_fingerprint.as_slice(),
            exact.request.as_str(),
            exact.fingerprint.as_str(),
            exact.binding.as_slice(),
            generation,
            lease.holder,
            lease.token
        ],
    )
    .map_err(|_| storage())?;
    Ok(())
}

pub(super) fn seal_all(
    db: &Connection,
    coords: [&str; 3],
    generation: i64,
) -> Result<(), DurableStorageError> {
    bound(db, coords)?;
    let next = generation.checked_add(1).ok_or_else(integrity)?;
    let [p, s, id] = coords;
    let changed = db.execute(
        "UPDATE bridge_sessions SET generation=? WHERE principal=? AND scope=? AND session=? AND generation=?",
        params![next,p,s,id,generation],
    ).map_err(|_| storage())?;
    if changed != 1 {
        return Err(integrity());
    }
    db.execute(
        "UPDATE bridge_markers SET phase='sealed' WHERE principal=? AND scope=? AND session=? AND phase='fresh'",
        coords,
    ).map_err(|_| storage())?;
    Ok(())
}

pub(super) fn seal_one(
    db: &Connection,
    [p, s, id]: [&str; 3],
    invocation: &InvocationId,
) -> Result<(), DurableStorageError> {
    let changed = db
        .execute(
            "UPDATE bridge_markers SET phase=CASE WHEN phase='fresh' THEN 'sealed' ELSE phase END
         WHERE principal=? AND scope=? AND session=? AND invocation=?",
            params![p, s, id, invocation.as_str()],
        )
        .map_err(|_| storage())?;
    if changed != 1 {
        return Err(integrity());
    }
    Ok(())
}

pub(super) fn consume(
    db: &Connection,
    [p, s, id]: [&str; 3],
    exact: &Commitment,
    execution: &ExecutionId,
) -> ResultOf<()> {
    let changed = db
        .execute(
            "UPDATE bridge_markers SET execution=?,phase='consumed'
         WHERE principal=? AND scope=? AND session=? AND invocation=? AND phase='fresh'",
            params![execution.as_str(), p, s, id, exact.invocation.as_str()],
        )
        .map_err(sql)?;
    if changed != 1 {
        return Err(StoreError::Corrupt);
    }
    Ok(())
}

pub(super) fn settlement(
    db: &Connection,
    coords: [&str; 3],
    invocation: &InvocationId,
    fingerprint: &raep_core::Fingerprint,
    response: &raep_types::Response,
) -> Result<(), DurableStorageError> {
    let [p, s, id] = coords;
    let mut query = db.prepare(READ).map_err(|_| storage())?;
    let mut rows = query
        .query(params![p, s, id, invocation.as_str()])
        .map_err(|_| storage())?;
    let row = rows.next().map_err(|_| storage())?.ok_or_else(integrity)?;
    let saved: Vec<u8> = row.get(0).map_err(|_| integrity())?;
    let request: String = row.get(1).map_err(|_| integrity())?;
    let domain_fp: String = row.get(2).map_err(|_| integrity())?;
    if saved != *fingerprint.as_bytes() {
        return Err(integrity());
    }
    let execution: Option<(String,String)> = db.query_row(
        "SELECT execution,fingerprint FROM executions WHERE principal=? AND scope=? AND session=? AND request=?",
        params![p,s,id,request], |r|Ok((r.get(0)?,r.get(1)?)),
    ).optional().map_err(|_| storage())?;
    match (phase(row)?, response, execution) {
        (
            Phase::Consumed(stored),
            raep_types::Response::Accepted(accepted),
            Some((recorded, fp)),
        ) if stored.as_str() == accepted.execution.as_str()
            && stored.as_str() == recorded
            && fp == domain_fp =>
        {
            Ok(())
        }
        (Phase::Sealed, raep_types::Response::Rejected(error), None)
            if error.code
                == raep_types::ErrorCode::Standard(raep_types::StandardErrorCode::Conflict) =>
        {
            Ok(())
        }
        _ => Err(integrity()),
    }
}
