//! Verify the file and engine before permitting typed `SQLite` effects.

use std::{
    fs::File,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    time::Duration,
};

use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement, TransactionTrait};
use sqlx::{
    ConnectOptions as _,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};

use super::{
    OpenError, close,
    lease::{self, Lease},
};

const DDL: &str = include_str!("../schema/sqlite.sql");
const APP: u32 = 0x4e52_5448;
const VERSION: u32 = 3;
const HOT_MAGIC: [u8; 8] = [0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7];

#[derive(Clone, Copy)]
enum Access {
    ReadOnly,
    ReadWrite,
}

fn pool(path: Option<&Path>, access: Access) -> DatabaseConnection {
    let readonly = matches!(access, Access::ReadOnly);
    let opts = SqliteConnectOptions::new()
        .busy_timeout(Duration::from_millis(250))
        .create_if_missing(false)
        .foreign_keys(true)
        .pragma("trusted_schema", "OFF");
    let opts = if let Some(path) = path {
        opts.filename(path).read_only(readonly)
    } else {
        opts.filename(":memory:").in_memory(true)
    };
    let opts = match access {
        Access::ReadOnly => opts,
        Access::ReadWrite => opts
            .pragma("synchronous", "EXTRA")
            .pragma("max_page_count", "65536"),
    };
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(2))
        .connect_lazy_with(opts.disable_statement_logging());
    sea_orm::SqlxSqliteConnector::from_sqlx_sqlite_pool(pool)
}

fn statement(sql: &'static str) -> Statement {
    Statement::from_string(DatabaseBackend::Sqlite, sql)
}

async fn verify<T>(
    db: DatabaseConnection,
    check: impl AsyncFnOnce(&DatabaseConnection) -> Result<T, OpenError>,
) -> Result<T, OpenError> {
    let result = check(&db).await;
    close(db).await?;
    result
}

async fn attest() -> Result<(), OpenError> {
    verify(pool(None, Access::ReadWrite), async |db| {
        let flags = db
            .query_all_raw(statement("PRAGMA compile_options"))
            .await
            .map_err(|_| OpenError::Limits)?;
        let mut length = false;
        let mut sql_length = false;
        for row in flags {
            let flag: String = row.try_get_by_index(0).map_err(|_| OpenError::Limits)?;
            if let Some(value) = flag.strip_prefix("MAX_LENGTH=") {
                if length || value != "131072" {
                    return Err(OpenError::Limits);
                }
                length = true;
            }
            if let Some(value) = flag.strip_prefix("MAX_SQL_LENGTH=") {
                if sql_length || value != "131072" {
                    return Err(OpenError::Limits);
                }
                sql_length = true;
            }
        }
        if !length || !sql_length {
            return Err(OpenError::Limits);
        }
        Ok(())
    })
    .await
}

fn preflight(path: &Path) -> Result<bool, OpenError> {
    let mut header = [0; 100];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(|_| OpenError::Format)?;
    if header.get(..16) != Some(b"SQLite format 3\x00")
        || header.get(16..20) != Some(&[16, 0, 1, 1])
        || header.get(60..64) != Some(&VERSION.to_be_bytes())
        || header.get(68..72) != Some(&APP.to_be_bytes())
    {
        return Err(OpenError::Format);
    }
    let mut suffix = path.as_os_str().to_owned();
    suffix.push("-journal");
    match File::open(suffix) {
        Ok(mut journal) => {
            if journal.metadata().map_err(|_| OpenError::Format)?.len() <= 512 {
                return Err(OpenError::Format);
            }
            let mut magic = [0; 8];
            journal
                .read_exact(&mut magic)
                .map_err(|_| OpenError::Format)?;
            if magic != HOT_MAGIC {
                return Err(OpenError::Format);
            }
            Ok(true)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(_) => Err(OpenError::Format),
    }
}

async fn scalar(db: &impl ConnectionTrait, sql: &'static str) -> Result<i64, OpenError> {
    db.query_one_raw(statement(sql))
        .await
        .map_err(|_| OpenError::Format)?
        .ok_or(OpenError::Format)?
        .try_get_by_index(0)
        .map_err(|_| OpenError::Format)
}

async fn schema(db: &impl ConnectionTrait) -> Result<(), OpenError> {
    let app = scalar(db, "PRAGMA application_id").await?;
    let version = scalar(db, "PRAGMA user_version").await?;
    let page_size = scalar(db, "PRAGMA page_size").await?;
    if app != i64::from(APP) || version != i64::from(VERSION) || page_size != 4096 {
        return Err(OpenError::Format);
    }
    let mut expected: Vec<&str> = DDL
        .split_terminator(';')
        .map(str::trim)
        .filter(|sql| !sql.is_empty())
        .collect();
    expected.sort_unstable();
    let rows = db.query_all_raw(statement(
        "SELECT CASE WHEN octet_length(sql) <= 4096 THEN sql END FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY sql COLLATE BINARY LIMIT 6",
    )).await.map_err(|_| OpenError::Format)?;
    let actual = rows
        .into_iter()
        .map(|row| {
            row.try_get_by_index::<String>(0)
                .map_err(|_| OpenError::Format)
        })
        .collect::<Result<Vec<_>, _>>()?;
    if actual != expected {
        return Err(OpenError::Format);
    }
    Ok(())
}

async fn limit(db: &DatabaseConnection) -> Result<(), OpenError> {
    let max = scalar(db, "PRAGMA max_page_count=65536").await?;
    if max != 65536
        || scalar(db, "PRAGMA foreign_keys").await? != 1
        || scalar(db, "PRAGMA synchronous").await? != 3
        || scalar(db, "PRAGMA trusted_schema").await? != 0
    {
        return Err(OpenError::Limits);
    }
    Ok(())
}

pub(super) async fn provision(path: PathBuf) -> Result<(), OpenError> {
    attest().await?;
    let destination = path.clone();
    let fresh = tokio::task::spawn_blocking(move || lease::provision_exclusive(&destination))
        .await
        .map_err(|_| OpenError::Task)??;
    let path_ref = path.as_path();
    verify(pool(Some(path_ref), Access::ReadWrite), async |db| {
        db.execute_unprepared("PRAGMA page_size=4096; PRAGMA journal_mode=DELETE")
            .await
            .map_err(|_| OpenError::Unavailable)?;
        limit(db).await?;
        let tx = db.begin().await.map_err(|_| OpenError::Unavailable)?;
        tx.execute_unprepared(DDL)
            .await
            .map_err(|_| OpenError::Unavailable)?;
        tx.execute_unprepared("PRAGMA application_id=1314018376; PRAGMA user_version=3")
            .await
            .map_err(|_| OpenError::Unavailable)?;
        schema(&tx).await?;
        tx.commit().await.map_err(|_| OpenError::Unavailable)
    })
    .await?;
    tokio::task::spawn_blocking(move || {
        if preflight(&path)? {
            return Err(OpenError::Format);
        }
        drop(fresh.seal_after_verified_provision()?);
        Ok(())
    })
    .await
    .map_err(|_| OpenError::Task)?
}

pub(super) async fn open(path: PathBuf) -> Result<(DatabaseConnection, Lease), OpenError> {
    attest().await?;
    let source = path.clone();
    let (held, hot) = tokio::task::spawn_blocking(move || {
        let held = lease::claim(&source)?;
        held.require_seal()?;
        Ok::<_, OpenError>((held, preflight(&source)?))
    })
    .await
    .map_err(|_| OpenError::Task)??;
    let path = path.as_path();
    if !hot {
        verify(pool(Some(path), Access::ReadOnly), async |db| {
            schema(db).await
        })
        .await?;
    }
    let db = pool(Some(path), Access::ReadWrite);
    let validated = async {
        schema(&db).await?;
        limit(&db).await
    }
    .await;
    if let Err(error) = validated {
        close(db).await?;
        return Err(error);
    }
    Ok((db, held))
}
