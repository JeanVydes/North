//! Write and consume bounded observation rows within their storage transaction.
use north_runtime::{Cursor, ExecutionId, Observation, Owner, Snapshot, State, StoreError};
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction};

use crate::records::{checked_tag, counter, label, load, outcome, payload};
use crate::{ResultOf, bound, codec, consistent_read, database, identity, owner_keys};

pub(super) async fn append(
    tx: &DatabaseTransaction,
    owner: &Owner,
    id: &ExecutionId,
    cursor: Cursor,
    event: &Observation,
) -> ResultOf<()> {
    let (kind, body) = match event {
        Observation::Started => ("started", None),
        Observation::Inference(event) => {
            let bytes = codec::encode_event(event)?;
            if codec::decode_event(&bytes)? != **event {
                return Err(StoreError::Corrupt);
            }
            ("inference", Some(bytes))
        }
        Observation::Terminal(outcome) => (label(State::Terminal(*outcome)), None),
    };
    let insert = bound(
        tx.get_database_backend(),
        "INSERT INTO observations (principal,scope,execution,position,kind,body) VALUES (?,?,?,?,?,?)",
        owner_keys(owner).into_iter().chain([
            identity(id.as_str()),
            counter(cursor.get())?.into(),
            kind.into(),
            body.into(),
        ]),
    )?;
    if tx
        .execute_raw(insert)
        .await
        .map_err(database)?
        .rows_affected()
        != 1
    {
        return Err(StoreError::Corrupt);
    }
    Ok(())
}

pub(super) async fn next(
    db: &DatabaseConnection,
    owner: &Owner,
    id: &ExecutionId,
    after: Cursor,
) -> ResultOf<Option<(Cursor, Observation)>> {
    let tx = consistent_read(db).await?;
    let state = load(&tx, owner, id).await?;
    let end = state.cursor();
    let event = match after.cmp(&end) {
        std::cmp::Ordering::Equal => None,
        std::cmp::Ordering::Greater => return Err(StoreError::Conflict),
        std::cmp::Ordering::Less => Some(read_event(&tx, owner, id, after, &state).await?),
    };
    tx.commit().await.map_err(database)?;
    Ok(event)
}

pub(super) async fn validate_tail(
    tx: &DatabaseTransaction,
    owner: &Owner,
    id: &ExecutionId,
    snapshot: &Snapshot,
) -> ResultOf<()> {
    if let Some(previous) = snapshot.cursor().get().checked_sub(1) {
        let _ = read_event(tx, owner, id, Cursor::new(previous), snapshot).await?;
    }
    Ok(())
}

async fn read_event(
    tx: &DatabaseTransaction,
    owner: &Owner,
    id: &ExecutionId,
    after: Cursor,
    snapshot: &Snapshot,
) -> ResultOf<(Cursor, Observation)> {
    let position = after.get().checked_add(1).ok_or(StoreError::Corrupt)?;
    let query = bound(
        tx.get_database_backend(),
        "SELECT CASE WHEN octet_length(kind) BETWEEN 1 AND 16 THEN kind END AS kind,
         body IS NOT NULL AS has_body,
         CASE WHEN octet_length(body) BETWEEN 1 AND 98304 THEN body END AS body
         FROM observations WHERE principal=? AND scope=? AND execution=? AND position=?",
        owner_keys(owner)
            .into_iter()
            .chain([identity(id.as_str()), counter(position)?.into()]),
    )?;
    let row = tx
        .query_one_raw(query)
        .await
        .map_err(database)?
        .ok_or(StoreError::Corrupt)?;
    let kind = checked_tag(&row, "kind")?;
    let body = payload(&row, "body", "has_body")?;
    let observation = match (kind.as_str(), body) {
        ("started", None) if position == 1 => Observation::Started,
        ("inference", Some(bytes)) if position > 1 => {
            Observation::Inference(Box::new(codec::decode_event(&bytes)?))
        }
        (other, None) if position == snapshot.cursor().get() => {
            let terminal = outcome(other)?;
            if snapshot.state() != State::Terminal(terminal) {
                return Err(StoreError::Corrupt);
            }
            Observation::Terminal(terminal)
        }
        _ => return Err(StoreError::Corrupt),
    };
    Ok((Cursor::new(position), observation))
}
