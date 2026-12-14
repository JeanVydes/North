//! Explicit fixture-only provisioning for the secure SQLite binary witness.
#![cfg(all(target_os = "linux", feature = "seaorm-sqlite"))]

#[tokio::test]
async fn provision_fixture() -> Result<(), north_store_sql::sqlite_open::OpenError> {
    let Some(path) = std::env::var_os("NORTH_SECURE_SQLITE_TEST_PATH") else {
        return Ok(());
    };
    north_store_sql::sqlite_open::provision(path.into()).await
}
