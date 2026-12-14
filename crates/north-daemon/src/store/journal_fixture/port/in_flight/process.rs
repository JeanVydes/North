//! Parent admits one provider socket and never completes the inference stream.
use super::{
    Boot, Check,
    restart::process::{no_retry, request, wait},
};
use raep_types::{Envelope, Event, FrameId, SessionId};
use std::{
    env,
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use tokio::io::AsyncWriteExt;

const TEST: &str = "store::journal_fixture::port::in_flight::accepted_partial_after_exit";
const PART: &str = r#"data: {"id":"fixture","object":"chat.completion.chunk","created":1,"model":"demo","choices":[{"index":0,"delta":{"role":"assistant","content":"café "},"finish_reason":null}]}

"#;

pub(super) fn exercise() -> Check {
    let root = tempfile::tempdir()?;
    let witness = FrameId::generate();
    let mut marker = File::create_new(root.path().join("parent"))?;
    marker.write_all(witness.as_str().as_bytes())?;
    marker.sync_all()?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let mut command = Command::new(env::current_exe()?);
    command
        .args(["--exact", TEST])
        .env("NORTH_IN_FLIGHT_ROOT", root.path())
        .env("NORTH_IN_FLIGHT_PARENT", witness.as_str())
        .env(
            "NORTH_IN_FLIGHT_PORT",
            listener.local_addr()?.port().to_string(),
        )
        .env_remove("NORTH_IN_FLIGHT_SESSION")
        .env("NORTH_PROVIDER_JOURNAL_TEST", "test-only")
        .env("NO_PROXY", "*")
        .env("no_proxy", "*");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut first = command.spawn()?;
    let upstream = runtime
        .block_on(async { tokio::time::timeout(Duration::from_secs(10), start(&listener)).await });
    // Keep the socket owned by the parent until the crash is externally observed.
    wait(&mut first)?;
    drop(upstream??);
    no_retry(&listener);
    let original = trace(&root.path().join("original"))?;
    let first = original.first().ok_or("missing original session")?;
    let session = &first.header.metadata.session;
    wait(
        &mut command
            .env("NORTH_IN_FLIGHT_SESSION", session.as_str())
            .spawn()?,
    )?;
    no_retry(&listener);
    let replay = trace(&root.path().join("replayed"))?;
    assert_eq!(replay.get(..original.len()), Some(original.as_slice()));
    Ok(())
}

async fn start(listener: &TcpListener) -> Check<tokio::net::TcpStream> {
    let mut stream = request(listener).await?;
    // A complete HTTP chunk carrying one valid SSE event. No last HTTP chunk,
    // usage record, provider terminal event or EOF can resolve the execution.
    let chunk = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{PART}\r\n",
        PART.len(),
    );
    stream.write_all(chunk.as_bytes()).await?;
    Ok(stream)
}

pub(super) fn boot(root: &Path) -> Check<Boot> {
    let expected = FrameId::new(env::var("NORTH_IN_FLIGHT_PARENT")?)?;
    let marker = root.join("parent");
    let meta = marker.symlink_metadata()?;
    if !root.is_absolute()
        || !root.symlink_metadata()?.is_dir()
        || !meta.is_file()
        || meta.len() > 512
        || fs::read_to_string(marker)? != expected.as_str()
        || env::var("NORTH_PROVIDER_JOURNAL_TEST").as_deref() != Ok("test-only")
    {
        return Err("missing isolated parent witness".into());
    }
    let boot = match env::var("NORTH_IN_FLIGHT_SESSION") {
        Ok(id) => Boot::Observe(SessionId::new(id)?),
        Err(env::VarError::NotPresent) => Boot::Original,
        Err(error) => return Err(error.into()),
    };
    for name in ["combined", "original", "replayed"] {
        match (&boot, name, root.join(name).symlink_metadata()) {
            (Boot::Original, _, Err(error)) | (_, "replayed", Err(error))
                if error.kind() == ErrorKind::NotFound => {}
            (Boot::Observe(_), "combined" | "original", Ok(file))
                if file.is_file() && file.len() > 0 => {}
            _ => return Err("refusing to use non-fixture state".into()),
        }
    }
    // The restarted child never loads the original file or its cursor.
    Ok(boot)
}

pub(super) async fn persist(path: PathBuf, trace: Vec<Envelope<Event>>) -> Check {
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        let file = File::create_new(path)?;
        serde_json::to_writer(&file, &trace)?;
        file.sync_all()
    })
    .await??;
    Ok(())
}

fn trace(path: &Path) -> Check<Vec<Envelope<Event>>> {
    let file = File::open(path)?;
    assert!(file.metadata()?.len() <= 65_536);
    Ok(serde_json::from_reader(file.take(65_536))?)
}
