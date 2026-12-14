//! Mount the same public behavioral oracle in each real relational engine.
#[path = "../../../tests/storage_contract/mod.rs"]
mod contract;
mod races;

use crate::RelationalStore;
use norte_core as scenario_sdk;

type Test = Result<(), Box<dyn std::error::Error>>;

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_shared_public_store_contract() -> Test {
    let (_directory, db) = crate::tests::database(false).await?;
    let store = RelationalStore { db: db.clone() };
    contract::assert_store_contract(&store).await?;
    races::verify(&store).await?;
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
    let diagnostic = |_: sea_orm::DbErr| -> Box<dyn std::error::Error> {
        "disposable relational fixture could not connect or initialize".into()
    };
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(4)
        .connect_timeout(Duration::from_secs(10))
        .acquire_timeout(Duration::from_secs(10))
        .sqlx_logging(false);
    configure(&mut options);
    let db = Database::connect(options).await.map_err(diagnostic)?;
    for statement in schema
        .split(';')
        .map(str::trim)
        .filter(|statement| !statement.is_empty())
    {
        db.execute_unprepared(statement).await.map_err(diagnostic)?;
    }
    let version = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT VERSION() AS version",
        ))
        .await
        .map_err(diagnostic)?
        .ok_or("fixture returned no engine version")?;
    let version: String = version.try_get("", "version").map_err(diagnostic)?;
    eprintln!("{label} engine {version}");
    let store = RelationalStore { db: db.clone() };
    contract::assert_store_contract(&store).await?;
    races::verify(&store).await?;
    db.close().await.map_err(diagnostic)?;
    Ok(())
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn postgres_shared_public_store_contract() -> Test {
    remote_contract(
        "PostgreSQL",
        "postgres://north_test:north_fixture_only@127.0.0.1:35432/north_conformance",
        include_str!("schema/postgres.sql"),
        |options| {
            options.map_sqlx_postgres_opts(sqlx::ConnectOptions::disable_statement_logging);
        },
    )
    .await
}

#[cfg(feature = "mysql")]
#[tokio::test]
async fn mysql_shared_public_store_contract() -> Test {
    remote_contract(
        "MySQL",
        "mysql://north_test:north_fixture_only@127.0.0.1:33306/north_conformance",
        include_str!("schema/mysql.sql"),
        |options| {
            options.map_sqlx_mysql_opts(sqlx::ConnectOptions::disable_statement_logging);
        },
    )
    .await
}
