//! Pending execution checkpoints, scoped to one fenced transaction.
//! An acceptance inserts an unobserved receipt. Only append advances it.

use super::{Connection, DurableStorageError, JournalEntry, ResultOf, codec, invalid, params, sql};
use raep_ports::PendingExecution;
use raep_types::{ExecutionId, ExecutionLifecycle, ResourceRef};

const MAX_PENDING: usize = 128;

fn validate(value: &PendingExecution, id: &ExecutionId, session: &str) -> ResultOf<()> {
    if &value.execution_id != id
        || value
            .last_lifecycle
            .as_ref()
            .is_some_and(ExecutionLifecycle::is_settled)
        || (value.last_lifecycle.is_some() && value.cursor.is_none())
        || (value.output_cursor.is_some() && (value.contract.is_none() || value.cursor.is_none()))
    {
        return Err(invalid("incoherent pending execution"));
    }
    match value.key.resource() {
        ResourceRef::Session(bound) if bound.as_str() == session => Ok(()),
        ResourceRef::Session(_) => Err(invalid("wrong pending session")),
        // For a registered invocation on a subresource, settlement must
        // independently establish membership against its owning receipt.
        _ if value.contract.is_some() => Ok(()),
        _ => Err(invalid("unbound submission")),
    }
}

pub(in super::super) fn load(
    tx: &Connection,
    key: [&str; 3],
    id: &ExecutionId,
) -> ResultOf<Option<PendingExecution>> {
    let [p, s, r] = key;
    let mut stmt = tx
        .prepare(
            "SELECT op_key,pending FROM pending_executions
         WHERE principal=? AND scope=? AND session=? AND execution=?",
        )
        .map_err(|e| sql(&e))?;
    let mut rows = stmt
        .query(params![p, s, r, id.as_str()])
        .map_err(|e| sql(&e))?;
    let Some(row) = rows.next().map_err(|e| sql(&e))? else {
        return Ok(None);
    };
    let value = decode(row, id, r)?;
    Ok(Some(value))
}

/// The caller owns the unique operation receipt. Never replace existing
/// evidence when an execution ID collides with a second acceptance.
pub(in super::super) fn insert(
    tx: &Connection,
    key: [&str; 3],
    value: &PendingExecution,
) -> ResultOf<()> {
    let [p, s, r] = key;
    validate(value, &value.execution_id, r)?;
    if value.cursor.is_some() {
        return Err(invalid("already observed execution"));
    }
    if count(tx, key)? >= MAX_PENDING {
        return Err(DurableStorageError::Capacity { max: MAX_PENDING });
    }
    let changed = tx
        .execute(
            "INSERT INTO pending_executions(principal,scope,session,execution,op_key,pending)
        VALUES(?,?,?,?,?,?) ON CONFLICT DO NOTHING",
            params![
                p,
                s,
                r,
                value.execution_id.as_str(),
                codec::encode_record(&value.key)?,
                codec::encode_record(value)?
            ],
        )
        .map_err(|e| sql(&e))?;
    if changed != 1 {
        return Err(invalid("duplicate pending execution"));
    }
    Ok(())
}

pub(super) fn advance(tx: &Connection, key: [&str; 3], entry: &JournalEntry) -> ResultOf<()> {
    let event = &entry.envelope.message;
    let Some(id) = event.execution() else {
        return Ok(());
    };
    let mut pending = load(tx, key, id)?.ok_or_else(|| invalid("missing pending execution"))?;
    if entry
        .operation
        .as_ref()
        .is_some_and(|op| op != &pending.key)
    {
        return Err(invalid("wrong operation key"));
    }
    let cursor = entry
        .cursor
        .as_ref()
        .ok_or_else(|| invalid("missing observation cursor"))?;
    pending.advance(event, cursor)?;
    let [p, s, r] = key;
    let changed = if event.is_terminal() {
        tx.execute("DELETE FROM pending_executions WHERE principal=? AND scope=? AND session=? AND execution=?",
            params![p, s, r, id.as_str()])
    } else {
        tx.execute("UPDATE pending_executions SET pending=? WHERE principal=? AND scope=? AND session=? AND execution=?",
            params![codec::encode_record(&pending)?, p, s, r, id.as_str()])
    }.map_err(|e| sql(&e))?;
    if changed != 1 {
        return Err(invalid("lost pending execution"));
    }
    Ok(())
}

fn count(tx: &Connection, key: [&str; 3]) -> ResultOf<usize> {
    let [p, s, r] = key;
    let discriminator = i64::try_from(MAX_PENDING)
        .ok()
        .and_then(|n| n.checked_add(1))
        .ok_or_else(|| invalid("invalid count bound"))?;
    let total: i64 = tx
        .query_row(
            "SELECT count(*) FROM (SELECT 1 FROM pending_executions
        WHERE principal=? AND scope=? AND session=? LIMIT ?)",
            params![p, s, r, discriminator],
            |row| row.get(0),
        )
        .map_err(|e| sql(&e))?;
    usize::try_from(total).map_err(|_| invalid("invalid pending count"))
}

/// Refuse the whole recovery before decoding if the set cannot fit.
pub(in super::super) fn list(
    tx: &Connection,
    key: [&str; 3],
    max: usize,
) -> ResultOf<Vec<PendingExecution>> {
    let total = count(tx, key)?;
    if total > max.min(MAX_PENDING) {
        return Err(DurableStorageError::RecoveryLimit {
            max: max.min(MAX_PENDING),
        });
    }
    let mut stmt = tx
        .prepare(
            "SELECT op_key,pending,execution FROM pending_executions
        WHERE principal=? AND scope=? AND session=? ORDER BY execution",
        )
        .map_err(|e| sql(&e))?;
    let mut rows = stmt.query(key).map_err(|e| sql(&e))?;
    let mut result = Vec::with_capacity(total);
    while let Some(row) = rows.next().map_err(|e| sql(&e))? {
        let id = ExecutionId::new(row.get::<_, String>(2).map_err(|e| sql(&e))?)
            .map_err(|_| invalid("invalid execution"))?;
        let [_, _, session] = key;
        let value = decode(row, &id, session)?;
        result.push(value);
    }
    Ok(result)
}

fn decode(row: &rusqlite::Row<'_>, id: &ExecutionId, session: &str) -> ResultOf<PendingExecution> {
    let blob = |n: usize| {
        row.get_ref(n)
            .map_err(|e| sql(&e))?
            .as_blob()
            .map_err(|_| invalid("invalid pending record"))
    };
    let value = codec::decode_record(blob(1)?)?;
    validate(&value, id, session)?;
    if codec::encode_record(&value.key)? != blob(0)? {
        return Err(invalid("inconsistent pending operation index"));
    }
    Ok(value)
}
