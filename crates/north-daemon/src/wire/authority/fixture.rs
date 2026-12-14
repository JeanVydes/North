//! Keep provider credentials and proxy settings confined to one test process.
//! Hold an actual SDK request open without providing a terminal response.
use super::{Check, Dispatcher, Host, Race, Window, execution_id};
use crate::{
    provider::{Provider, ProviderConfig},
    store::SqliteStore,
    supervisor::Supervisor,
};
use north_runtime::{ExecutionId, Outcome, Owner, PrincipalId, Revision, ScopeId, State, Store};
use raep_types::InvocationId;
use std::{
    env, io::ErrorKind, net::TcpListener, num::NonZeroUsize, path::Path, process::Command,
    sync::Arc, time::Duration,
};
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

fn owner() -> Check<Owner> {
    Ok(Owner::new(
        PrincipalId::new("alice")?,
        ScopeId::new("local")?,
    ))
}

pub(super) fn exercise(window: Window, test: &str) -> Check {
    if let Some(directory) = env::var_os("NORTH_TAKEOVER_TEST_DIR") {
        let root = Path::new(&directory);
        if env::var("NORTH_PROVIDER_TAKEOVER_TEST").as_deref() != Ok("test-only") {
            return Err("fixture credential not installed".into());
        }
        std::fs::create_dir(root)?;
        let db = SqliteStore::open(&root.join("state"))?;
        let id = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(12), run(db, window)).await?
            })?;
        return Ok(std::fs::write(root.join("execution"), id.as_str())?);
    }
    let directory = tempfile::tempdir()?;
    let root = directory.path().join("witness");
    let status = Command::new(env::current_exe()?)
        .args(["--exact", test])
        .env("NORTH_TAKEOVER_TEST_DIR", &root)
        .env("NORTH_PROVIDER_TAKEOVER_TEST", "test-only")
        .env("NO_PROXY", "*")
        .env("no_proxy", "*")
        .status()?;
    assert!(status.success());
    // Also require a durable result after the entire server process is gone.
    let id = ExecutionId::new(std::fs::read_to_string(root.join("execution"))?)?;
    let store = SqliteStore::open(&root.join("state"))?;
    let result = store.snapshot(&owner()?, &id)?;
    assert_eq!(result.revision(), Revision::new(3));
    assert_eq!(result.state(), State::Terminal(Outcome::Indeterminate));
    assert_eq!(store.pending(&owner()?, NonZeroUsize::MIN)?, []);
    Ok(())
}

fn config(listener: &TcpListener) -> Check<ProviderConfig> {
    let source = r#"{"provider":"fixture","model":"demo","base_url":"http://127.0.0.1:PORT/",
        "route":"chat/completions","credential_env":"NORTH_PROVIDER_TAKEOVER_TEST",
        "selection":{"mode":"explicit"}}"#
        .replace(":PORT/", &format!(":{}/", listener.local_addr()?.port()));
    Ok(serde_json::from_str(&source)?)
}

async fn run(db: SqliteStore, window: Window) -> Check<ExecutionId> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let config = config(&listener)?;
    let fingerprint = config.binding_fingerprint();
    let user = owner()?;
    let bound = NonZeroUsize::MIN;
    let stop = CancellationToken::new();
    let (supervisor, worker) = Supervisor::start(
        db,
        Provider::open(config)?,
        &user,
        bound,
        bound,
        stop.clone(),
    )
    .await?;
    let host = Arc::new(Host::new(user, supervisor, fingerprint)?);
    let server = Dispatcher::new(host, window)?;
    let id = drive(&server, &listener).await?;
    stop.cancel();
    worker.await??;
    assert!(
        listener
            .accept()
            .is_err_and(|e| e.kind() == ErrorKind::WouldBlock)
    );
    Ok(id)
}

async fn drive(server: &Dispatcher, listener: &TcpListener) -> Check<ExecutionId> {
    let first = server.connect().await?;
    let second = server.connect().await?;
    assert_ne!(first.id(), second.id());
    assert_eq!(first.principal(), second.principal());
    let old = server.attach(&first, None).await?;
    let job = server.submit(&first, &old).await?;
    let mut peer = tokio::net::TcpListener::from_std(listener.try_clone()?)?
        .accept()
        .await?
        .0;
    let mut line = [0; b"POST /chat/completions HTTP/1.1\r\n".len()];
    peer.read_exact(&mut line).await?;
    assert_eq!(&line, b"POST /chat/completions HTTP/1.1\r\n");
    Race {
        server,
        first: &first,
        old: &old,
        second: &second,
        job: &job,
        invocation: InvocationId::generate(),
    }
    .run()
    .await?;
    server.protocol.release_connection(first.id());
    server.protocol.release_connection(second.id());
    drop(peer);
    Ok(execution_id(&job)?)
}
