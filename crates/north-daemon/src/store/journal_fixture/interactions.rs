//! Durable protocol challenges, not host approval grants. Each call belongs
//! inside the caller's fenced transaction, independently of replay retention.
//! No row means no challenges; the fixture does not detect deletion of a row.

use super::{ResultOf, codec, invalid, receipts::MAX_OPERATIONS, sql};
use raep_core::OperationKey;
use raep_ports::{
    DurableStorageError, InteractionDenial, InteractionLedger, OperationIntent,
    OperationReservation,
};
use raep_types::{Event, InteractionId, ResourceRef, Response};
use rusqlite::{Connection, params};

mod tests;

fn load(tx: &Connection, key: [&str; 3]) -> ResultOf<InteractionLedger> {
    let mut stmt = tx
        .prepare("SELECT body FROM interaction_ledgers WHERE principal=? AND scope=? AND session=?")
        .map_err(|e| sql(&e))?;
    let mut rows = stmt.query(key).map_err(|e| sql(&e))?;
    let Some(row) = rows.next().map_err(|e| sql(&e))? else {
        return Ok(InteractionLedger::default());
    };
    let body = row
        .get_ref(0)
        .map_err(|e| sql(&e))?
        .as_blob()
        .map_err(|_| invalid("invalid interaction ledger"))?;
    let ledger: InteractionLedger = codec::decode_record(body)?;
    // The pinned ledger is a transparent sorted map; a duplicate identifier
    // could otherwise silently replace a consumed challenge with an open one.
    if ledger.unresolved_count() > MAX_OPERATIONS || codec::encode_record(&ledger)? != body {
        return Err(invalid("inconsistent interaction ledger"));
    }
    Ok(ledger)
}

fn save(tx: &Connection, key: [&str; 3], ledger: &InteractionLedger) -> ResultOf<()> {
    if ledger.unresolved_count() == 0 {
        tx.execute(
            "DELETE FROM interaction_ledgers WHERE principal=? AND scope=? AND session=?",
            key,
        )
        .map_err(|e| sql(&e))?;
    } else {
        let [principal, scope, session] = key;
        let body = codec::encode_record(ledger)?;
        tx.execute(
            "INSERT INTO interaction_ledgers(principal,scope,session,body) VALUES(?,?,?,?)
             ON CONFLICT(principal,scope,session) DO UPDATE SET body=excluded.body",
            params![principal, scope, session, body],
        )
        .map_err(|e| sql(&e))?;
    }
    Ok(())
}

/// Check unresolved challenges separately from admission receipts, before recovery.
pub(super) fn check_bound(tx: &Connection, key: [&str; 3], max: usize) -> ResultOf<()> {
    if load(tx, key)?.unresolved_count() > max {
        return Err(DurableStorageError::RecoveryLimit { max });
    }
    Ok(())
}

/// Only project newly validated events; never reconstruct from retained history.
pub(super) fn observe(
    tx: &Connection,
    key: [&str; 3],
    event: &Event,
    limit: usize,
) -> ResultOf<()> {
    if !matches!(event, Event::Interaction(_)) && !event.is_terminal() {
        return Ok(());
    }
    let mut ledger = load(tx, key)?;
    ledger.observe(event, limit.min(MAX_OPERATIONS))?;
    save(tx, key, &ledger)
}

/// After replay and capacity checks, reserve exactly once with the new receipt.
/// A denial is not a storage error and must not create an operation record.
pub(super) fn claim(
    tx: &Connection,
    key: [&str; 3],
    reservation: &OperationReservation,
) -> ResultOf<Result<(), InteractionDenial>> {
    let OperationIntent::RespondInteraction {
        interaction,
        answer,
    } = &reservation.intent
    else {
        return Err(invalid("missing interaction intent"));
    };
    let [_, _, session] = key;
    if reservation.session.as_str() != session
        || !matches!(reservation.key.resource(), ResourceRef::Session(id) if id == &reservation.session)
    {
        return Err(invalid("mismatched interaction session"));
    }
    let mut ledger = load(tx, key)?;
    if let Err(denied) = ledger.claim(
        &reservation.key,
        interaction,
        answer,
        reservation.now_millis,
    ) {
        return Ok(Err(denied));
    }
    save(tx, key, &ledger)?;
    Ok(Ok(()))
}

/// Supply the original receipt's challenge on a conclusive result only.
/// Indeterminate operations retain the claim even across a restart.
pub(super) fn settle(
    tx: &Connection,
    key: [&str; 3],
    operation: &OperationKey,
    id: &InteractionId,
    outcome: &Response,
) -> ResultOf<()> {
    let [_, _, session] = key;
    if !matches!(operation.resource(), ResourceRef::Session(value) if value.as_str() == session) {
        return Err(invalid("mismatched settlement session"));
    }
    let mut ledger = load(tx, key)?;
    ledger.settle(operation, id, outcome)?;
    save(tx, key, &ledger)
}
