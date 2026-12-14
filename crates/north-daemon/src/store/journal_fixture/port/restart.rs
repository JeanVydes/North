//! Reopen the exact completed stream, not a replay engine or a dispatch
//! permit. Two disposable databases cannot establish atomic fresh admission.
//! Never bind this composition outside the process witness.
pub(super) mod peer;
pub(super) mod process;

use super::{
    super::{WallMillis, events::Retention, sql},
    FixturePort, Journal,
};
use crate::{
    provider::{Provider, ProviderConfig},
    store::SqliteStore,
    supervisor::Supervisor,
    wire::{Host, restart_server},
};
use north_runtime::{Cursor, Outcome, Owner, PrincipalId, Revision, ScopeId, State, Usage};
use raep_ports::{Authenticator, DurableSessionJournal, DurableStorageError, ExecutionControl};
use raep_types::{
    AdvertisedCapability, ClientId, Envelope, Event, Negotiate, SessionId, StandardCapability,
};
use std::{
    env,
    fs::File,
    num::NonZeroUsize,
    path::Path,
    sync::{Arc, atomic::Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;
pub(super) const BEARER: &str = "restart-only-north-fixture-credential";

enum Boot {
    Original,
    Observe(SessionId),
}

#[test]
fn completed_stream_after_process_exit() -> Check {
    let Some(directory) = env::var_os("NORTH_JOURNAL_RESTART_DIR") else {
        return process::exercise();
    };
    let root = Path::new(&directory);
    if env::var("NORTH_PROVIDER_JOURNAL_TEST").as_deref() != Ok("test-only") {
        return Err("isolated fixture credential missing".into());
    }
    let boot = match env::var("NORTH_JOURNAL_RESTART_SESSION") {
        Ok(id) => Boot::Observe(SessionId::new(id)?),
        Err(env::VarError::NotPresent) => Boot::Original,
        Err(error) => return Err(error.into()),
    };
    process::check_directory(root, &boot)?;
    let owner = Owner::new(PrincipalId::new("alice")?, ScopeId::new("restart")?);
    let journal = Journal::open(&root.join("journal"), owner.clone())?;
    if matches!(boot, Boot::Original) {
        // RAEP checks the returned lease against Unix wall time. Thereafter
        // only explicit advances of this private fixture clock change its time.
        journal.advance_to(WallMillis(now()?))?;
    }
    let host = SqliteStore::open(&root.join("host"))?;
    let port = Arc::new(FixturePort::new(journal));
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            tokio::time::timeout(
                Duration::from_secs(15),
                serve(root, boot, host, owner, port),
            )
            .await?
        })
}

pub(super) fn now() -> Check<i64> {
    Ok(i64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}

async fn serve(
    root: &Path,
    boot: Boot,
    db: SqliteStore,
    owner: Owner,
    port: Arc<FixturePort>,
) -> Check {
    let address = env::var("NORTH_JOURNAL_RESTART_PORT")?.parse::<u16>()?;
    let source = r#"{"provider":"fixture","model":"demo","base_url":"http://127.0.0.1:PORT/",
        "route":"chat/completions","credential_env":"NORTH_PROVIDER_JOURNAL_TEST",
        "selection":{"mode":"explicit"}}"#
        .replace(":PORT/", &format!(":{address}/"));
    let config: ProviderConfig = serde_json::from_str(&source)?;
    let fingerprint = config.binding_fingerprint();
    let stop = CancellationToken::new();
    let bound = NonZeroUsize::MIN;
    let (supervisor, worker) = Supervisor::start(
        db,
        Provider::open(config)?,
        &owner,
        bound,
        bound,
        stop.clone(),
    )
    .await?;
    let host = Arc::new(Host::new(owner.clone(), supervisor.clone(), fingerprint)?);
    let blocked = Arc::new(peer::NoDispatch::default());
    let execution: Arc<dyn ExecutionControl> = match boot {
        Boot::Original => host.clone(),
        Boot::Observe(_) => blocked.clone(),
    };
    let (server, access) = restart_server(host, execution, port.clone(), BEARER)?;
    let connection = negotiate(&server, &access).await?;
    let peer = peer::Peer {
        server: &server,
        connection: &connection,
        access: &access,
    };
    let trace = peer.read(&boot, &port).await?;
    check_host(&supervisor, &owner, &trace).await?;
    persist(root, &boot, trace).await?;
    if matches!(boot, Boot::Original) {
        // No Close, ACK, release, graceful shutdown or Drop.
        std::process::exit(0);
    }
    server.release_connection(connection.id());
    stop.cancel();
    worker.await??;
    assert_eq!(blocked.0.load(Ordering::SeqCst), 0);
    Ok(())
}

pub(super) async fn negotiate(
    server: &raep_server::ProtocolServer,
    access: &impl Authenticator<Error = raep_http::auth::AuthError>,
) -> Check<raep_server::ConnectionContext> {
    let offer = Negotiate {
        client: ClientId::generate(),
        capabilities: vec![AdvertisedCapability::Known(
            StandardCapability::DurableRecovery,
        )],
    };
    let (connection, accepted) =
        server.negotiate(access.authenticate(BEARER).await?, offer, now()?)?;
    assert!(
        accepted
            .capabilities
            .contains(StandardCapability::DurableRecovery)
    );
    Ok(connection)
}

async fn check_host(supervisor: &Supervisor, owner: &Owner, trace: &[Envelope<Event>]) -> Check {
    let wire = trace
        .first()
        .and_then(|e| e.message.execution())
        .ok_or("missing execution")?;
    let id = north_runtime::ExecutionId::new(wire.as_str())?;
    let state = supervisor.open_session_snapshot(owner, &id).await?;
    assert_eq!(state.state(), State::Terminal(Outcome::Completed));
    assert_eq!(state.revision(), Revision::new(4));
    assert_eq!(state.cursor(), Cursor::new(4));
    assert_eq!(state.usage(), Usage::new(Some(3), Some(2)));
    Ok(())
}

async fn persist(root: &Path, boot: &Boot, trace: Vec<Envelope<Event>>) -> Check {
    let path = root.join(match boot {
        Boot::Original => "original",
        Boot::Observe(_) => "replayed",
    });
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        let file = File::create_new(path)?;
        serde_json::to_writer(&file, &trace)?;
        file.sync_all()
    })
    .await??;
    Ok(())
}

pub(super) async fn lease(port: &FixturePort, session: &SessionId) -> Check<(u64, WallMillis)> {
    let id = session.clone();
    let (token, expiry) = port
        .work(move |journal| {
            journal.write(|tx, _| {
                tx.query_row(
                    "SELECT token,deadline FROM resources
                 WHERE principal=? AND scope=? AND session=? AND holder IS NOT NULL",
                    journal.key(&id),
                    |row| Ok((row.get::<_, i64>(0)?, WallMillis(row.get(1)?))),
                )
                .map_err(|error| sql(&error))
            })
        })
        .await?;
    Ok((u64::try_from(token)?, expiry))
}

async fn check_store(
    port: &FixturePort,
    session: &SessionId,
    old_token: Option<u64>,
    trace: &[Envelope<Event>],
) -> Check {
    let (token, _) = lease(port, session).await?;
    if let Some(stale) = old_token {
        assert!(token > stale);
        assert!(
            matches!(port.pending_work(session.as_str(), 8, stale).await,
            Err(DurableStorageError::StaleOwner { fencing_token }) if fencing_token == stale)
        );
    }
    let pending = port.pending_work(session.as_str(), 8, token).await?;
    assert_eq!(pending.executions, []);
    assert_eq!(pending.submissions, []);
    let session = session.clone();
    let tail = port
        .work(move |journal| journal.tail(&session, token, Retention::FULL))
        .await?;
    assert_eq!(tail.high_water, 7);
    assert_eq!(tail.entries.len(), trace.len());
    let positions = [
        "0:ready", "1:ready", "1:open", "2:6", "3:10", "3:closed", "4:done",
    ];
    for ((entry, delivered), cursor) in tail.entries.iter().zip(trace).zip(positions) {
        assert_eq!(&entry.envelope, delivered);
        assert_eq!(entry.stream(), &tail.stream);
        assert_eq!(
            entry
                .cursor
                .as_ref()
                .map(raep_ports::ObservationCursor::as_str),
            Some(cursor)
        );
    }
    Ok(())
}
