//! Exercise the same domain receipts on either side of two hard process
//! exits. This is not RAEP replay: the host has already scoped the requests.
use super::*;
use crate::{provider::Provider, supervisor::Supervisor};
use north_runtime::Prompt;
use std::{env, io::ErrorKind, net::TcpListener, path::Path, process::Command, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

const PARTIAL: &str = "café 🧭";

fn submission(key: &str, candidate: &str) -> Check<Submission> {
    Ok(Submission::new(
        Some(SessionId::new("open")?),
        RequestKey::new(key)?,
        Fingerprint::new("same-input")?,
        ExecutionId::new(candidate)?,
    ))
}

#[test]
fn process_lease_and_crash_recovery() -> Check {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("state");
    let run = |stage: &str| -> Check {
        let status = Command::new(env::current_exe()?)
            .args([
                "--exact",
                "store::tests::restart::north_storage_process_witness",
            ])
            .env("NORTH_STORE_TEST_DIR", temp.path())
            .env("NORTH_STORE_TEST_STAGE", stage)
            .env("NORTH_PROVIDER_LOCAL_TEST", "test-only")
            .env("NO_PROXY", "*")
            .env("no_proxy", "*")
            .status()?;
        assert!(status.success());
        assert!(temp.path().join(stage).exists());
        Ok(())
    };
    let db = SqliteStore::open(&path)?;
    run("contend")?;
    drop(db);
    run("crash")?;
    let user = owner()?;
    verify_bounded_startup(&SqliteStore::open(&path)?, &user)?;
    run("stream")?;
    run("restart")?;
    verify_reopen(&SqliteStore::open(&path)?, &user)
}

fn verify_bounded_startup(db: &SqliteStore, user: &Owner) -> Check {
    assert!(matches!(
        recover(db, user, NonZeroUsize::MIN),
        Err(StoreError::Limit)
    ));
    assert_eq!(
        db.snapshot(user, &ExecutionId::new("reserved")?)?,
        Snapshot::admitted()
    );
    assert_eq!(
        db.snapshot(user, &ExecutionId::new("started")?)?.state(),
        State::Active
    );
    assert_eq!(
        db.snapshot(user, &ExecutionId::new("cancelling")?)?.state(),
        State::Cancelling
    );
    Ok(())
}

#[test]
fn north_storage_process_witness() -> Check {
    let Some(directory) = env::var_os("NORTH_STORE_TEST_DIR") else {
        return Ok(());
    };
    let directory = Path::new(&directory);
    let path = directory.join("state");
    let stage = env::var("NORTH_STORE_TEST_STAGE")?;
    let marker = directory.join(&stage);
    match stage.as_str() {
        "contend" => assert!(matches!(SqliteStore::open(&path), Err(Error::Lease(_)))),
        "crash" => seed_and_exit(&SqliteStore::open(&path)?, &marker)?,
        "stream" | "restart" => {
            let db = SqliteStore::open(&path)?;
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(async {
                    tokio::time::timeout(Duration::from_secs(12), reopen(db, &stage, &marker))
                        .await?
                })?;
        }
        _ => return Err("unknown test stage".into()),
    }
    std::fs::File::create_new(marker)?;
    Ok(())
}

fn seed_and_exit(db: &SqliteStore, marker: &Path) -> Check {
    let user = owner()?;
    db.create(
        &user,
        &RequestKey::new("create")?,
        &Fingerprint::new("session")?,
        &SessionId::new("open")?,
    )?;
    for key in ["reserved", "started", "cancelling"] {
        let job = submission(key, key)?;
        let id = job.execution();
        assert_eq!(db.admit(&user, &job)?, Admission::Fresh(id.clone()));
        if key != "reserved" {
            let active = db.change(&user, id, Revision::new(0), Change::Start)?;
            if key == "cancelling" {
                let state = db.change(&user, id, active.revision(), Change::Cancel)?;
                assert_eq!(state.state(), State::Cancelling);
            }
        }
    }
    std::fs::File::create_new(marker)?;
    // Intentionally bypass Drop on the connection and process lease.
    std::process::exit(0)
}

async fn reopen(db: SqliteStore, stage: &str, marker: &Path) -> Check {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let config = r#"{"provider":"fixture","model":"demo","base_url":"http://127.0.0.1:PORT/",
        "route":"chat/completions","credential_env":"NORTH_PROVIDER_LOCAL_TEST",
        "selection":{"mode":"explicit"}}"#
        .replace(":PORT/", &format!(":{}/", listener.local_addr()?.port()));
    let provider = Provider::open(serde_json::from_str(&config)?)?;
    let user = owner()?;
    let stop = CancellationToken::new();
    let bound = NonZeroUsize::new(4).ok_or("bound")?;
    let (supervisor, worker) =
        Supervisor::start(db, provider, &user, bound, bound, stop.clone()).await?;
    for key in ["reserved", "started", "cancelling"] {
        check_retry(&supervisor, &user, key).await?;
    }
    assert_no_send(&listener);
    if stage == "stream" {
        stream_and_exit(&supervisor, &user, &listener, marker).await?;
    }
    check_retry(&supervisor, &user, "partial").await?;
    stop.cancel();
    worker.await??;
    // Keep the listener live until every worker has drained. Even a connection
    // opened and then abandoned by an accidental retry would be queued.
    assert_no_send(&listener);
    Ok(())
}

fn assert_no_send(listener: &TcpListener) {
    assert!(
        listener
            .accept()
            .is_err_and(|e| e.kind() == ErrorKind::WouldBlock)
    );
}

async fn check_retry(supervisor: &Supervisor, user: &Owner, key: &str) -> Check {
    let id = ExecutionId::new(key)?;
    let settled = supervisor.open_session_snapshot(user, &id).await?;
    let expected = if key == "reserved" {
        Outcome::Cancelled
    } else {
        Outcome::Indeterminate
    };
    assert_eq!(settled.state(), State::Terminal(expected));
    let replay = supervisor
        .submit(
            user,
            submission(key, "must-not-be-created")?,
            Prompt::new("same input")?,
        )
        .await?;
    assert_eq!(replay, id);
    assert_eq!(supervisor.open_session_snapshot(user, &id).await?, settled);
    Ok(())
}

async fn stream_and_exit(
    supervisor: &Supervisor,
    user: &Owner,
    listener: &TcpListener,
    marker: &Path,
) -> Check {
    // A new scoped key with the same text is legitimate. Hold the response
    // open after a single delta, and crash only after its commit is observable.
    let id = supervisor
        .submit(
            user,
            submission("partial", "partial")?,
            Prompt::new("same input")?,
        )
        .await?;
    assert_eq!(id, ExecutionId::new("partial")?);
    let (mut peer, _) = tokio::net::TcpListener::from_std(listener.try_clone()?)?
        .accept()
        .await?;
    let mut request = [0; b"POST /chat/completions HTTP/1.1\r\n".len()];
    peer.read_exact(&mut request).await?;
    assert_eq!(&request, b"POST /chat/completions HTTP/1.1\r\n");
    let frame = concat!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        r#"data: {"id":"test","object":"chat.completion.chunk","created":1,"model":"demo","choices":[{"index":0,"delta":{"role":"assistant","content":"café 🧭"},"finish_reason":null}]}"#,
        "\n\n"
    );
    peer.write_all(frame.as_bytes()).await?;
    let observed = supervisor.next(user, &id, Cursor::new(1)).await?;
    assert_eq!(
        observed,
        Some((Cursor::new(2), Observation::Text(Delta::new(PARTIAL)?)))
    );
    assert_eq!(
        supervisor.open_session_snapshot(user, &id).await?.state(),
        State::Active
    );
    assert_no_send(listener);
    std::fs::File::create_new(marker)?;
    std::process::exit(0)
}

fn verify_reopen(db: &SqliteStore, user: &Owner) -> Check {
    assert_eq!(db.pending(user, NonZeroUsize::MIN)?, []);
    for (key, revision, outcome) in [
        ("reserved", 1, Outcome::Cancelled),
        ("started", 2, Outcome::Indeterminate),
        ("cancelling", 3, Outcome::Indeterminate),
        ("partial", 3, Outcome::Indeterminate),
    ] {
        let request = submission(key, "unused")?;
        let id = ExecutionId::new(key)?;
        assert_eq!(db.receipt(user, &request)?, Some(id.clone()));
        assert_eq!(db.admit(user, &request)?, Admission::Replay(id.clone()));
        let snapshot = db.snapshot(user, &id)?;
        assert_eq!(snapshot.revision(), Revision::new(revision));
        assert_eq!(snapshot.state(), State::Terminal(outcome));
        assert_eq!(snapshot.usage(), Usage::default());
        let mut expected = Vec::new();
        if key != "reserved" {
            expected.push(Observation::Started);
        }
        if key == "partial" {
            expected.push(Observation::Text(Delta::new(PARTIAL)?));
        }
        expected.push(Observation::Terminal(outcome));
        let mut cursor = Cursor::new(0);
        for event in expected {
            let next = Cursor::new(cursor.get().checked_add(1).ok_or("cursor")?);
            assert_eq!(db.next(user, &id, cursor)?, Some((next, event)));
            cursor = next;
        }
        assert_eq!(snapshot.cursor(), cursor);
        assert_eq!(db.next(user, &id, cursor)?, None);
    }
    Ok(())
}
