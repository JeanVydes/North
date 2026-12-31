//! Corruption fail-closed checks for `SQLite` observation and usage rows.

use super::{Cursor, DatabaseConnection, Owner, Snapshot, StoreError, Submission, Test};
use crate::{admission, observe, records};
use sea_orm::ConnectionTrait;

pub(super) async fn reject_corrupt_rows(
    db: &DatabaseConnection,
    owner: &Owner,
    first: &Submission,
    observed: Cursor,
    finished: &Snapshot,
) -> Test {
    let id = first.execution();
    db.execute_unprepared(
        "CREATE TABLE body_copy AS SELECT body FROM observations WHERE position=3",
    )
    .await?;
    db.execute_unprepared("UPDATE observations SET body=zeroblob(98305) WHERE position=3")
        .await?;
    assert!(matches!(
        observe::next(db, owner, id, observed).await,
        Err(StoreError::Corrupt)
    ));
    db.execute_unprepared(
        "UPDATE observations SET body=(SELECT body FROM body_copy) WHERE position=3",
    )
    .await?;
    assert_eq!(records::snapshot(db, owner, id).await?, *finished);
    db.execute_unprepared("UPDATE observations SET body=x'FF' WHERE position=3")
        .await?;
    assert!(matches!(
        admission::receipt(db, owner, first).await,
        Err(StoreError::Corrupt)
    ));
    assert!(matches!(
        admission::admit(db, None, owner, first).await,
        Err(StoreError::Corrupt)
    ));
    db.execute_unprepared(
        "UPDATE observations SET body=(SELECT body FROM body_copy) WHERE position=3",
    )
    .await?;
    db.execute_unprepared(
        "UPDATE executions SET usage_payload=zeroblob(98305) WHERE state='active'",
    )
    .await?;
    assert!(matches!(
        records::snapshot(db, owner, id).await,
        Err(StoreError::Corrupt)
    ));
    assert!(matches!(
        admission::receipt(db, owner, first).await,
        Err(StoreError::Corrupt)
    ));
    assert!(matches!(
        admission::admit(db, None, owner, first).await,
        Err(StoreError::Corrupt)
    ));
    let count = db
        .query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM executions",
        ))
        .await?
        .ok_or("missing count")?;
    assert_eq!(count.try_get::<i64>("", "count")?, 2);
    Ok(())
}
