//! A killed process leaves committed ownership intact; no implicit takeover.

use north_runtime::{
    Admission, Change, ExecutionId, Fingerprint, Owner, PrincipalId, RequestKey, ResultContract,
    ResultTtl, RetainedResultStore, RetainedStatus, RetentionPolicy, Revision, ScopeId, State,
    Store, StoreError, Submission,
};
use sea_orm::{ConnectOptions, Database, DatabaseBackend, DatabaseConnection};
use std::{
    error::Error as StdError,
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

use crate::{Error, RelationalStore, owner};

const ROLE: &str = "NORTH_RELATIONAL_CRASH_ENGINE";
const MARKER: &str = "NORTH_RELATIONAL_CRASH_MARKER";

fn request() -> Result<(Owner, Submission), Box<dyn StdError>> {
    let owner = Owner::new(PrincipalId::new("crash-owner")?, ScopeId::new("fixture")?);
    let request = Submission::new(
        None,
        RequestKey::new("started")?,
        Fingerprint::new("exact")?,
        ExecutionId::new("stranded")?,
    )
    .with_retention(RetentionPolicy::new(
        ResultContract::new("crashed", std::num::NonZeroU32::MIN)?,
        ResultTtl::new(60_000)?,
        crate::retained::V5_MAX_BYTES,
    ));
    Ok((owner, request))
}

pub(in crate::conformance) async fn verify_crash(
    db: &DatabaseConnection,
) -> Result<(), Box<dyn StdError>> {
    let engine = match db.get_database_backend() {
        DatabaseBackend::Postgres => "postgres",
        DatabaseBackend::MySql => "mysql",
        _ => return Err("remote crash fixture requires a remote database".into()),
    };
    let scratch = tempfile::tempdir()?;
    let marker = scratch.path().join("committed");
    let mut process = Command::new(std::env::current_exe()?)
        .args(["--exact", "conformance::remote_owner::crash::crash_child"])
        .env(ROLE, engine)
        .env(MARKER, &marker)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let ready = tokio::time::timeout(
        Duration::from_secs(15),
        wait_committed(&mut process, &marker),
    )
    .await;
    let kill = process.kill();
    let exit = process.wait();
    ready??;
    kill?;
    assert!(!exit?.success(), "crash child cannot exit successfully");

    assert!(matches!(
        owner::claim(db).await,
        Err(StoreError::Backend(Error::Ownership))
    ));
    let (owner, request) = request()?;
    let store = RelationalStore {
        db: db.clone(),
        epoch: None,
    };
    let observed = store.snapshot(&owner, request.execution()).await?;
    assert_eq!(observed.state(), State::Active);
    assert_eq!(observed.revision(), Revision::new(1));
    assert_eq!(
        store
            .read_retained(&owner, None, request.execution())
            .await?,
        RetainedStatus::Pending
    );
    assert!(matches!(
        store.pending(&owner, std::num::NonZeroUsize::MIN).await,
        Err(StoreError::Backend(Error::Ownership))
    ));
    assert_eq!(store.snapshot(&owner, request.execution()).await?, observed);
    Ok(())
}

async fn wait_committed(process: &mut Child, marker: &Path) -> Result<(), Box<dyn StdError>> {
    loop {
        if process.try_wait()?.is_some() {
            return Err("crash child exited before its committed witness".into());
        }
        if marker.is_file() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn crash_child() -> Result<(), Box<dyn StdError>> {
    // This entry is invoked only by the parent, which has initialized the
    // disposable database. It does not create or alter a schema on its own.
    let Some(engine) = std::env::var_os(ROLE) else {
        return Ok(());
    };
    let marker = std::env::var_os(MARKER).ok_or("missing parent marker path")?;
    let url = match engine.to_str() {
        #[cfg(feature = "postgres")]
        Some("postgres") => super::super::POSTGRES_FIXTURE,
        #[cfg(feature = "mysql")]
        Some("mysql") => super::super::MYSQL_FIXTURE,
        _ => return Err("invalid remote crash fixture engine".into()),
    };
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(1)
        .connect_timeout(Duration::from_secs(5))
        .acquire_timeout(Duration::from_secs(5))
        .sqlx_logging(false);
    let db = Database::connect(options).await.map_err(crate::database)?;
    let epoch = owner::claim(&db).await?;
    let store = RelationalStore {
        db,
        epoch: Some(epoch),
    };
    let (owner, request) = request()?;
    assert!(matches!(
        store.admit(&owner, &request).await?,
        Admission::Fresh(_)
    ));
    let _ = store
        .change(&owner, request.execution(), Revision::new(0), Change::Start)
        .await?;
    std::fs::write(marker, b"committed")?;
    std::future::pending::<()>().await;
    Ok(())
}
