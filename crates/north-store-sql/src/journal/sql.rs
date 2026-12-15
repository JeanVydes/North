//! Serializable session changes under the same pool and physical owner as North.
use super::{
    Error, Journal, Result, Session, invalid,
    records::{self, CHUNK, Id, Keys, LIMIT, Records},
    unavailable,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseTransaction as Tx, Statement, Value};

pub(super) fn query(
    tx: &Tx,
    sql: &'static str,
    values: impl IntoIterator<Item = Value>,
) -> Result<Statement> {
    crate::bound(tx.get_database_backend(), sql, values).map_err(unavailable)
}

pub(super) fn bytes(id: &Id) -> Value {
    id.to_vec().into()
}

impl Journal {
    pub(super) async fn change<T: Send>(
        &self,
        resource: &str,
        token: u64,
        reservation: Option<(&raep_core::OperationKey, T)>,
        apply: impl FnOnce(&mut Session) -> Result<T> + Send,
    ) -> Result<T> {
        let id = self.namespace.resource_id(resource)?;
        let tx = crate::mutation(&self.db, self.epoch.as_ref())
            .await
            .map_err(unavailable)?;
        let (revision, before) = load(&tx, &id).await?;
        if revision.is_none() {
            return Err(Error::StaleOwner {
                fencing_token: token,
            });
        }
        let mut state = records::decode(&self.namespace, resource, &before)?;
        state.check(token)?;
        let original = records::keys(&state)?;
        if let Some((key, conflict)) = reservation {
            let hash = self.namespace.binding(key)?;
            if original.contains(&hash) && !state.operations.contains_key(key) {
                return Err(invalid("operation hash collision"));
            }
            let row = tx
                .query_one_raw(query(
                    &tx,
                    "SELECT resource FROM raep_keys WHERE operation_key=?",
                    [bytes(&hash)],
                )?)
                .await
                .map_err(unavailable)?;
            if let Some(row) = row {
                let owner: Vec<u8> = row.try_get("", "resource").map_err(unavailable)?;
                if owner != id {
                    return Ok(conflict);
                }
                if !original.contains(&hash) {
                    return Err(invalid("missing reservation"));
                }
            } else if original.contains(&hash) {
                return Err(invalid("missing operation binding"));
            }
        }
        let result = apply(&mut state)?;
        let next = records::keys(&state)?;
        let deadline = state
            .header
            .lease
            .as_ref()
            .map(|lease| lease.expires_at_millis);
        let after = records::encode_session(state)?;
        if before != after {
            save(&tx, &id, revision, &before, &after).await?;
            bind(&tx, &id, &original, &next).await?;
        }
        let at = super::now()?;
        if deadline.is_none_or(|expiry| expiry <= at) {
            return Err(Error::StaleOwner {
                fencing_token: token,
            });
        }
        tx.commit().await.map_err(unavailable)?;
        Ok(result)
    }
}

pub(super) async fn load(tx: &Tx, id: &Id) -> Result<(Option<i64>, Records)> {
    let sql = if tx.get_database_backend() == DatabaseBackend::Sqlite {
        "SELECT revision,chunks FROM raep_sessions WHERE resource=?"
    } else {
        "SELECT revision,chunks FROM raep_sessions WHERE resource=? FOR UPDATE"
    };
    let Some(row) = tx
        .query_one_raw(query(tx, sql, [bytes(id)])?)
        .await
        .map_err(unavailable)?
    else {
        return Ok((None, Records::new()));
    };
    let revision: i64 = row.try_get("", "revision").map_err(unavailable)?;
    let count: i64 = row.try_get("", "chunks").map_err(unavailable)?;
    if !(1..=1024).contains(&count) || revision < 0 {
        return Err(invalid("invalid session metadata"));
    }
    let sum=tx.query_one_raw(query(tx,"SELECT 1 AS oversized FROM raep_segments WHERE resource=? GROUP BY resource HAVING SUM(octet_length(payload)) > 8388608 OR COUNT(*) <> ?",[bytes(id),count.into()])?).await.map_err(unavailable)?;
    if sum.is_some() {
        return Err(invalid("oversized journal"));
    }
    let rows=tx.query_all_raw(query(tx,"SELECT record_id,segment,payload FROM raep_segments WHERE resource=? ORDER BY record_id,segment LIMIT 1025",[bytes(id)])?).await.map_err(unavailable)?;
    if i64::try_from(rows.len()) != Ok(count) {
        return Err(invalid("incorrect session segment count"));
    }
    let mut records = Records::new();
    let mut remaining = LIMIT;
    for row in rows {
        let key: Vec<u8> = row.try_get("", "record_id").map_err(unavailable)?;
        let segment: i64 = row.try_get("", "segment").map_err(unavailable)?;
        let payload: Vec<u8> = row.try_get("", "payload").map_err(unavailable)?;
        let entry = records
            .entry(key.try_into().map_err(|_| invalid("invalid record ID"))?)
            .or_default();
        if payload.is_empty()
            || payload.len() > CHUNK
            || usize::try_from(segment)
                .ok()
                .and_then(|n| n.checked_mul(CHUNK))
                != Some(entry.len())
        {
            return Err(invalid("invalid journal segment"));
        }
        remaining = remaining
            .checked_sub(payload.len())
            .ok_or_else(|| invalid("oversized session"))?;
        entry.extend(payload);
    }
    Ok((Some(revision), records))
}

pub(super) async fn one(
    tx: &Tx,
    sql: &'static str,
    values: impl IntoIterator<Item = Value>,
) -> Result<()> {
    let result = tx
        .execute_raw(query(tx, sql, values)?)
        .await
        .map_err(unavailable)?;
    if result.rows_affected() != 1 {
        return Err(invalid("stale protocol state"));
    }
    Ok(())
}

async fn bind(tx: &Tx, id: &Id, old: &Keys, new: &Keys) -> Result<()> {
    for key in old.difference(new) {
        one(
            tx,
            "DELETE FROM raep_keys WHERE operation_key=? AND resource=?",
            [bytes(key), bytes(id)],
        )
        .await?;
    }
    for key in new.difference(old) {
        one(
            tx,
            "INSERT INTO raep_keys(operation_key,resource) VALUES(?,?)",
            [bytes(key), bytes(id)],
        )
        .await?;
    }
    Ok(())
}

pub(super) async fn save(
    tx: &Tx,
    id: &Id,
    revision: Option<i64>,
    old: &Records,
    new: &Records,
) -> Result<()> {
    let count = new
        .values()
        .try_fold(0usize, |n, data| n.checked_add(data.len().div_ceil(CHUNK)))
        .ok_or_else(|| invalid("segment count overflow"))?;
    let count = i64::try_from(count).map_err(unavailable)?;
    if let Some(rev) = revision {
        let next = rev
            .checked_add(1)
            .ok_or_else(|| invalid("revision exhausted"))?;
        one(
            tx,
            "UPDATE raep_sessions SET revision=?,chunks=? WHERE resource=? AND revision=?",
            [next.into(), count.into(), bytes(id), rev.into()],
        )
        .await?;
    } else {
        one(
            tx,
            "INSERT INTO raep_sessions(resource,revision,chunks) VALUES(?,0,?)",
            [bytes(id), count.into()],
        )
        .await?;
    }
    for (key, data) in old {
        if new.get(key) != Some(data) {
            tx.execute_raw(query(
                tx,
                "DELETE FROM raep_segments WHERE resource=? AND record_id=?",
                [bytes(id), bytes(key)],
            )?)
            .await
            .map_err(unavailable)?;
        }
    }
    for (key, data) in new {
        if old.get(key) == Some(data) {
            continue;
        }
        for (part, slice) in data.chunks(CHUNK).enumerate() {
            one(
                tx,
                "INSERT INTO raep_segments(resource,record_id,segment,payload) VALUES(?,?,?,?)",
                [
                    bytes(id),
                    bytes(key),
                    i64::try_from(part).map_err(unavailable)?.into(),
                    slice.to_vec().into(),
                ],
            )
            .await?;
        }
    }
    Ok(())
}
