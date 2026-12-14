//! Parent-side oracle. Both processes have the same endpoint and credentials;
//! the second is given a session ID but no prior stream, cursor or trace.
use super::{Boot, Check};
use raep_types::{
    ContentPart, Envelope, Event, ExecutionLifecycle, ExecutionObservation,
    ExecutionObservationPayload, ExecutionOutcome, FrameId, MessageEvent, MessageId, Observed,
    PartAdded, PartDelta, SessionId,
};
use std::{
    env,
    fs::File,
    io::{ErrorKind, Read},
    net::TcpListener,
    path::Path,
    process::{Child, Command},
    time::{Duration, Instant},
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

const TEST: &str = "store::journal_fixture::port::restart::completed_stream_after_process_exit";

pub(super) fn exercise() -> Check {
    let root = tempfile::tempdir()?;
    let witness = FrameId::generate();
    std::fs::write(root.path().join("parent"), witness.as_str())?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let mut command = Command::new(env::current_exe()?);
    command
        .args(["--exact", TEST])
        .env("NORTH_JOURNAL_RESTART_DIR", root.path())
        .env("NORTH_JOURNAL_RESTART_WITNESS", witness.as_str())
        .env(
            "NORTH_JOURNAL_RESTART_PORT",
            listener.local_addr()?.port().to_string(),
        )
        .env_remove("NORTH_JOURNAL_RESTART_SESSION")
        .env("NORTH_PROVIDER_JOURNAL_TEST", "test-only")
        .env("NO_PROXY", "*")
        .env("no_proxy", "*");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut first = command.spawn()?;
    let response = runtime
        .block_on(async { tokio::time::timeout(Duration::from_secs(10), answer(&listener)).await });
    wait(&mut first)?;
    response??;
    no_retry(&listener);
    let original = trace(&root.path().join("original"))?;
    let session = verify(&original)?;
    let mut observer = command
        .env("NORTH_JOURNAL_RESTART_SESSION", session.as_str())
        .spawn()?;
    wait(&mut observer)?;
    no_retry(&listener);
    let replay = trace(&root.path().join("replayed"))?;
    assert_eq!(replay, original);
    Ok(())
}

// Do not let an inherited variable turn an existing database into a test
// fixture. Observe must reopen both exact files, never initialize replacements.
pub(super) fn check_directory(root: &Path, boot: &Boot) -> Check {
    let expected = FrameId::new(env::var("NORTH_JOURNAL_RESTART_WITNESS")?)?;
    let marker = root.join("parent");
    let metadata = marker.symlink_metadata()?;
    if !root.is_absolute()
        || !root.symlink_metadata()?.is_dir()
        || !metadata.is_file()
        || metadata.len() > 512
        || std::fs::read_to_string(marker)? != expected.as_str()
    {
        return Err("missing private parent witness".into());
    }
    for name in ["host", "journal", "original"] {
        match (boot, root.join(name).symlink_metadata()) {
            (Boot::Original, Err(error)) if error.kind() == ErrorKind::NotFound => (),
            (Boot::Observe(_), Ok(file)) if file.is_file() && file.len() > 0 => (),
            _ => return Err("unexpected restart fixture contents".into()),
        }
    }
    Ok(())
}

pub(in crate::store::journal_fixture::port) fn wait(child: &mut Child) -> Check {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            assert!(status.success());
            return Ok(());
        }
        if start.elapsed() >= Duration::from_secs(20) {
            child.kill()?;
            child.wait()?;
            return Err("restart witness timed out".into());
        }
        // Watchdog polling only. Ordering uses process exit and committed events.
        std::thread::park_timeout(Duration::from_millis(5));
    }
}

pub(in crate::store::journal_fixture::port) fn no_retry(listener: &TcpListener) {
    assert!(
        listener
            .accept()
            .is_err_and(|e| e.kind() == ErrorKind::WouldBlock)
    );
}

pub(in crate::store::journal_fixture::port) async fn answer(listener: &TcpListener) -> Check {
    let mut stream = request(listener).await?;
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        BODY.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(BODY.as_bytes()).await?;
    stream.shutdown().await?;
    Ok(())
}

pub(in crate::store::journal_fixture::port) async fn request(
    listener: &TcpListener,
) -> Check<tokio::net::TcpStream> {
    let (mut stream, _) = tokio::net::TcpListener::from_std(listener.try_clone()?)?
        .accept()
        .await?;
    let mut reader = BufReader::new((&mut stream).take(65_536));
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    if line != "POST /chat/completions HTTP/1.1\r\n" {
        return Err("unexpected provider request".into());
    }
    let mut size = None;
    loop {
        line.clear();
        if reader.read_line(&mut line).await? == 0 {
            return Err("truncated request".into());
        }
        if line == "\r\n" {
            break;
        }
        if let Some((name, len)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            size = Some(len.trim().parse::<u16>()?);
        }
    }
    let len = size.ok_or("missing request length")?;
    if len == 0 {
        return Err("empty provider request".into());
    }
    reader.read_exact(&mut vec![0; usize::from(len)]).await?;
    Ok(stream)
}

const BODY: &str = r#"data: {"id":"fixture","object":"chat.completion.chunk","created":1,"model":"demo","choices":[{"index":0,"delta":{"role":"assistant","content":"café "},"finish_reason":null}]}

data: {"id":"fixture","object":"chat.completion.chunk","created":1,"model":"demo","choices":[{"index":0,"delta":{"content":"🧭"},"finish_reason":null}]}

data: {"id":"fixture","object":"chat.completion.chunk","created":1,"model":"demo","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}

data: {"id":"fixture","object":"chat.completion.chunk","created":1,"model":"demo","choices":[],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}

data: [DONE]

"#;

fn trace(path: &Path) -> Check<Vec<Envelope<Event>>> {
    let file = File::open(path)?;
    assert!(file.metadata()?.len() <= 65_536);
    Ok(serde_json::from_reader(file.take(65_536))?)
}

fn verify(trace: &[Envelope<Event>]) -> Check<&SessionId> {
    let first = trace.first().ok_or("missing first event")?;
    let execution = first.message.execution().ok_or("missing execution")?;
    let id = MessageId::new(execution.as_str())?;
    let lifecycle = |phase| {
        Event::Execution(ExecutionObservationPayload {
            execution_id: execution.clone(),
            observation: ExecutionObservation::Lifecycle(phase),
        })
    };
    let message = |value| {
        Event::Message(Observed {
            execution: execution.clone(),
            value,
        })
    };
    let expected = [
        lifecycle(ExecutionLifecycle::Admitted),
        lifecycle(ExecutionLifecycle::Active),
        message(MessageEvent::Opened(id.clone())),
        message(MessageEvent::PartAdded(PartAdded {
            message: id.clone(),
            index: 0,
            part: ContentPart::Text("café ".into()),
        })),
        message(MessageEvent::PartDelta(PartDelta {
            message: id.clone(),
            index: 0,
            offset: 6,
            text: "🧭".into(),
        })),
        message(MessageEvent::Closed(id)),
        lifecycle(ExecutionLifecycle::Settled {
            outcome: ExecutionOutcome::Completed { stop_reason: None },
        }),
    ];
    assert_eq!(trace.len(), expected.len());
    for (actual, wanted) in trace.iter().zip(expected) {
        assert_eq!(actual.message, wanted);
    }
    Ok(&first.header.metadata.session)
}
