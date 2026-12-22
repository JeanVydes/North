//! Relational implementation of North storage with opt-in secure `SQLite` composition.

mod admission;
mod codec;
mod observe;
mod owner;
mod records;
mod session;
#[cfg(all(target_os = "linux", feature = "sqlite-secure"))]
pub mod sqlite_open;
mod store;

#[cfg(all(test, any(feature = "sqlite", feature = "postgres", feature = "mysql")))]
#[path = "../tests/private/conformance.rs"]
mod conformance;
#[cfg(all(test, feature = "sqlite"))]
#[path = "../tests/private/sqlite.rs"]
mod tests;

use std::fmt::{self, Write as _};
pub use store::RelationalStore;

use north_runtime::{Owner, StoreError, Stored};
use sea_orm::{
    AccessMode, DatabaseBackend, DatabaseConnection, DatabaseTransaction, DbErr, IsolationLevel,
    SqliteTransactionMode, Statement, TransactionOptions, TransactionTrait, Value,
};

type ResultOf<T> = Stored<T, Error>;

/// Sanitized database failure. Driver-supplied diagnostics and credentials are
/// never retained as sources on this product boundary.
#[derive(thiserror::Error)]
pub enum Error {
    /// The bounded connection pool could not provide a connection.
    #[error("relational connection unavailable")]
    Connection,
    /// The driver did not confirm the operation outcome.
    #[error("relational outcome unavailable")]
    Operation,
    /// The selected engine has no verified implementation for this operation.
    #[error("unsupported relational backend")]
    Unsupported,
    /// This store does not hold the exact current database write epoch.
    #[error("relational write ownership unavailable")]
    Ownership,
}
impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

fn database(error: DbErr) -> StoreError<Error> {
    let category = match error {
        DbErr::ConnectionAcquire(_) | DbErr::Conn(_) => Error::Connection,
        _ => Error::Operation,
    };
    drop(error);
    StoreError::Backend(category)
}

fn identity(value: &str) -> Value {
    value.as_bytes().to_vec().into()
}

fn owner_keys(owner: &Owner) -> [Value; 2] {
    [
        identity(owner.principal().as_str()),
        identity(owner.scope().as_str()),
    ]
}

// Statements here are closed, static declarations, not arbitrary caller SQL.
// Question marks appear only as bind placeholders in these declarations.
fn bound(
    backend: DatabaseBackend,
    sql: &'static str,
    values: impl IntoIterator<Item = Value>,
) -> ResultOf<Statement> {
    let mut sections = sql.split('?');
    let mut statement = sections.next().unwrap_or_default().to_owned();
    for (index, section) in (1..).zip(sections) {
        if backend == DatabaseBackend::Postgres {
            write!(statement, "${index}").map_err(|_| StoreError::Corrupt)?;
        } else {
            statement.push('?');
        }
        statement.push_str(section);
    }
    Ok(Statement::from_sql_and_values(backend, statement, values))
}

async fn mutation(
    db: &DatabaseConnection,
    epoch: Option<&owner::WriteEpoch>,
) -> ResultOf<DatabaseTransaction> {
    let options = match db.get_database_backend() {
        DatabaseBackend::Sqlite => TransactionOptions {
            sqlite_transaction_mode: Some(SqliteTransactionMode::Immediate),
            ..Default::default()
        },
        DatabaseBackend::Postgres | DatabaseBackend::MySql => TransactionOptions {
            isolation_level: Some(IsolationLevel::ReadCommitted),
            ..Default::default()
        },
        _ => return Err(StoreError::Backend(Error::Unsupported)),
    };
    let tx = db.begin_with_options(options).await.map_err(database)?;
    owner::require(&tx, epoch).await?;
    Ok(tx)
}

async fn recovery_read(
    db: &DatabaseConnection,
    epoch: Option<&owner::WriteEpoch>,
) -> ResultOf<DatabaseTransaction> {
    if db.get_database_backend() == DatabaseBackend::Sqlite {
        return consistent_read(db).await;
    }
    let tx = db
        .begin_with_config(
            Some(IsolationLevel::RepeatableRead),
            Some(AccessMode::ReadWrite),
        )
        .await
        .map_err(database)?;
    owner::require(&tx, epoch).await?;
    Ok(tx)
}

async fn consistent_read(db: &DatabaseConnection) -> ResultOf<DatabaseTransaction> {
    match db.get_database_backend() {
        DatabaseBackend::Sqlite => db.begin().await.map_err(database),
        DatabaseBackend::Postgres | DatabaseBackend::MySql => db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await
            .map_err(database),
        _ => Err(StoreError::Backend(Error::Unsupported)),
    }
}

fn unique(error: &DbErr) -> bool {
    matches!(
        error.sql_err(),
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
    )
}
