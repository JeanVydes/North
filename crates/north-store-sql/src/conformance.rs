//! Mount the same public behavioral oracle in each real relational engine.
#[path = "../../../tests/storage_contract/mod.rs"]
mod contract;
mod races;
#[cfg(any(feature = "postgres", feature = "mysql"))]
mod remote_owner;
mod retained;
#[path = "../../../tests/storage_contract/retained_cancel.rs"]
mod retained_cancel;

use crate::RelationalStore;
use norte_core as scenario_sdk;

type Test = Result<(), Box<dyn std::error::Error>>;

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_shared_public_store_contract() -> Test {
    let (_directory, db) = crate::tests::database(false).await?;
    let store = RelationalStore {
        db: db.clone(),
        epoch: None,
    };
    contract::assert_store_contract(&store).await?;
    races::verify(&store).await?;
    retained::verify(&store).await?;
    retained_cancel::verify(&store).await?;
    crate::retained::verify_clock_floor(&store).await?;
    db.close().await?;
    Ok(())
}

#[cfg(any(feature = "postgres", feature = "mysql"))]
async fn remote_contract(
    label: &str,
    url: &str,
    schema: &str,
    configure: impl FnOnce(&mut sea_orm::ConnectOptions),
) -> Test {
    use sea_orm::{ConnectOptions, ConnectionTrait, Database, Statement};
    use std::time::Duration;

    // Only fixed loopback endpoints in disposable CI services. No user
    // supplied DSNs, product configuration, or production TLS policy.
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(4)
        .connect_timeout(Duration::from_secs(10))
        .acquire_timeout(Duration::from_secs(10))
        .sqlx_logging(false);
    configure(&mut options);
    let db = Database::connect(options)
        .await
        .map_err(|error| fixture_error("connect", None, &error))?;
    for (index, statement) in schema
        .split(';')
        .map(str::trim)
        .filter(|statement| !statement.is_empty())
        .enumerate()
    {
        db.execute_unprepared(statement)
            .await
            .map_err(|error| fixture_error("schema", Some(index), &error))?;
    }
    let version = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT VERSION() AS version",
        ))
        .await
        .map_err(|error| fixture_error("version query", None, &error))?
        .ok_or("fixture returned no engine version")?;
    let version: String = version
        .try_get("", "version")
        .map_err(|error| fixture_error("version decode", None, &error))?;
    eprintln!("{label} engine {version}");
    let store = remote_owner::verify(&db).await?;
    contract::assert_store_contract(&store).await?;
    races::verify(&store).await?;
    retained::verify(&store).await?;
    retained_cancel::verify(&store).await?;
    crate::retained::verify_clock_floor(&store).await?;
    let epoch = store.epoch.as_ref().ok_or("missing remote owner")?;
    crate::owner::release(&db, epoch).await?;
    remote_owner::verify_crash(&db).await?;
    db.close()
        .await
        .map_err(|error| fixture_error("close", None, &error))?;
    Ok(())
}

#[cfg(any(feature = "postgres", feature = "mysql"))]
fn fixture_error(
    stage: &str,
    index: Option<usize>,
    error: &sea_orm::DbErr,
) -> Box<dyn std::error::Error> {
    use sea_orm::{DbErr, RuntimeErr};

    let (category, inner) = match error {
        DbErr::ConnectionAcquire(_) => ("pool acquire", None),
        DbErr::Conn(inner) => ("connection", Some(inner)),
        DbErr::Exec(inner) => ("execute", Some(inner)),
        DbErr::Query(inner) => ("query", Some(inner)),
        _ => ("adapter", None),
    };
    let sqlstate = match inner {
        Some(RuntimeErr::SqlxError(error)) => error
            .as_database_error()
            .and_then(sqlx::error::DatabaseError::code)
            .filter(|code| {
                code.len() == 5
                    && code
                        .bytes()
                        .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
            }),
        _ => None,
    };
    #[cfg(feature = "mysql")]
    let mysql_number = match inner {
        Some(RuntimeErr::SqlxError(error)) => error
            .as_database_error()
            .and_then(|error| error.try_downcast_ref::<sqlx::mysql::MySqlDatabaseError>())
            .map(sqlx::mysql::MySqlDatabaseError::number),
        _ => None,
    };
    #[cfg(not(feature = "mysql"))]
    let mysql_number: Option<u16> = None;

    format!(
        "disposable fixture: {stage}; statement index (zero-based) {index:?}; {category}; SQLSTATE {}; MySQL number {mysql_number:?}",
        sqlstate.as_deref().unwrap_or("not available"),
    ).into()
}

#[cfg(feature = "postgres")]
const POSTGRES_FIXTURE: &str =
    "postgres://north_test:north_fixture_only@127.0.0.1:35432/north_conformance";

#[cfg(feature = "postgres")]
#[tokio::test]
async fn postgres_shared_public_store_contract() -> Test {
    remote_contract(
        "PostgreSQL",
        POSTGRES_FIXTURE,
        include_str!("schema/postgres.sql"),
        |options| {
            options.map_sqlx_postgres_opts(sqlx::ConnectOptions::disable_statement_logging);
        },
    )
    .await
}

#[cfg(feature = "mysql")]
const MYSQL_FIXTURE: &str =
    "mysql://north_test:north_fixture_only@127.0.0.1:33306/north_conformance";

#[cfg(feature = "mysql")]
#[tokio::test]
async fn mysql_shared_public_store_contract() -> Test {
    remote_contract(
        "MySQL",
        MYSQL_FIXTURE,
        include_str!("schema/mysql.sql"),
        |options| {
            options.map_sqlx_mysql_opts(sqlx::ConnectOptions::disable_statement_logging);
        },
    )
    .await
}
