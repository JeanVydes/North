//! Remote write epoch, separate from carrier authority and SQLite file ownership.

use north_runtime::StoreError;
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseTransaction};

#[cfg(all(test, any(feature = "postgres", feature = "mysql")))]
use sea_orm::{DatabaseConnection, TransactionTrait};

use crate::{Error, ResultOf, bound, database};

/// Not a network or process lease. An epoch orders commits in one database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WriteEpoch(i64);

fn ownership() -> StoreError<Error> {
    StoreError::Backend(Error::Ownership)
}

async fn row(tx: &DatabaseTransaction, sql: &'static str) -> ResultOf<(i64, bool)> {
    let query = bound(tx.get_database_backend(), sql, [])?;
    let row = tx
        .query_one_raw(query)
        .await
        .map_err(database)?
        .ok_or(StoreError::Corrupt)?;
    let epoch: i64 = row.try_get("", "epoch").map_err(|_| StoreError::Corrupt)?;
    let held: bool = row.try_get("", "held").map_err(|_| StoreError::Corrupt)?;
    if epoch < 0 || epoch == 0 && held {
        return Err(StoreError::Corrupt);
    }
    Ok((epoch, held))
}

pub(super) async fn require(
    tx: &DatabaseTransaction,
    expected: Option<&WriteEpoch>,
) -> ResultOf<()> {
    match (tx.get_database_backend(), expected) {
        (DatabaseBackend::Sqlite, None) => Ok(()),
        (DatabaseBackend::Postgres | DatabaseBackend::MySql, Some(expected)) => {
            // FOR SHARE (not PostgreSQL FOR KEY SHARE) conflicts with owner
            // updates while allowing independent writes by the same epoch.
            let (epoch, held) = row(
                tx,
                "SELECT epoch,held FROM north_write_owner WHERE singleton=1 FOR SHARE",
            )
            .await?;
            if held && epoch == expected.0 {
                Ok(())
            } else {
                Err(ownership())
            }
        }
        _ => Err(ownership()),
    }
}

#[cfg(all(test, any(feature = "postgres", feature = "mysql")))]
async fn exclusive(db: &DatabaseConnection) -> ResultOf<(DatabaseTransaction, i64, bool)> {
    if !matches!(
        db.get_database_backend(),
        DatabaseBackend::Postgres | DatabaseBackend::MySql
    ) {
        return Err(ownership());
    }
    let tx = db.begin().await.map_err(database)?;
    let (epoch, held) = row(
        &tx,
        "SELECT epoch,held FROM north_write_owner WHERE singleton=1 FOR UPDATE NOWAIT",
    )
    .await?;
    Ok((tx, epoch, held))
}

#[cfg(all(test, any(feature = "postgres", feature = "mysql")))]
async fn compare(
    tx: &DatabaseTransaction,
    previous: i64,
    held: bool,
    next: i64,
    next_held: bool,
) -> ResultOf<()> {
    let query = bound(
        tx.get_database_backend(),
        "UPDATE north_write_owner SET epoch=?,held=? WHERE singleton=1 AND epoch=? AND held=?",
        [next.into(), next_held.into(), previous.into(), held.into()],
    )?;
    match tx
        .execute_raw(query)
        .await
        .map_err(database)?
        .rows_affected()
    {
        1 => Ok(()),
        0 => Err(ownership()),
        _ => Err(StoreError::Corrupt),
    }
}

/// Claim only a known vacant owner. No TTL, takeover, or unsafe retry.
/// A failed or ambiguous commit returns no token and may leave the row held.
#[cfg(all(test, any(feature = "postgres", feature = "mysql")))]
pub(super) async fn claim(db: &DatabaseConnection) -> ResultOf<WriteEpoch> {
    let (tx, current, held) = exclusive(db).await?;
    if held {
        return Err(ownership());
    }
    let next = current.checked_add(1).ok_or(StoreError::Limit)?;
    compare(&tx, current, false, next, true).await?;
    tx.commit().await.map_err(database)?;
    Ok(WriteEpoch(next))
}

/// The calling host must first stop intake and drain the supervisor and all
/// owned tasks, including external effects. Do not call this from Drop.
/// A crashed holder cannot release itself; this API provides no forced reset.
#[cfg(all(test, any(feature = "postgres", feature = "mysql")))]
pub(super) async fn release(db: &DatabaseConnection, expected: &WriteEpoch) -> ResultOf<()> {
    let (tx, current, held) = exclusive(db).await?;
    if !held || current != expected.0 {
        return Err(ownership());
    }
    compare(&tx, current, true, current, false).await?;
    tx.commit().await.map_err(database)
}
