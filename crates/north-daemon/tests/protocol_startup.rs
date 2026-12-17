//! Readiness is an assembled authenticated RAEP carrier, not a bound socket.
#![cfg(target_os = "linux")]

mod startup;

use raep_client::Client;
use raep_net::Endpoint;
use raep_types::{ClientId, Negotiate};
use std::{
    error::Error,
    fs, io,
    net::{SocketAddr, TcpListener},
    path::Path,
    process::Command,
    time::Duration,
};
use tokio::sync::Semaphore;

type Check<T = ()> = Result<T, Box<dyn Error>>;
const TOKEN: &str = "north-fixture-only-protocol-bearer-00001";

fn configure(
    path: &Path,
    listen: SocketAddr,
    upstream: SocketAddr,
    limits: &str,
) -> io::Result<()> {
    fs::write(
        path,
        format!(
            r#"
[daemon]
listen = "{listen}"
principal = "fixture"
scope = "local"

[supervisor]
parallelism = 1
recovery_bound = 1

[provider]
provider = "fixture"
model = "demo"
base_url = "http://{upstream}/"
route = "chat/completions"
credential_env = "FIXTURE_API_KEY"

[provider.selection]
mode = "explicit"

[raep]
{limits}
"#
        ),
    )
}

fn daemon(path: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_northd"));
    command
        .env_clear()
        .args(["--config"])
        .arg(path)
        .env("NORTH_DAEMON_TOKEN", TOKEN);
    command
}

#[tokio::test]
async fn memory_daemon_applies_protocol_limits_before_ready() -> Check {
    let directory = tempfile::tempdir()?;
    let config = directory.path().join("config.toml");
    let occupied = TcpListener::bind("127.0.0.1:0")?;
    let upstream = TcpListener::bind("127.0.0.1:0")?;
    upstream.set_nonblocking(true)?;

    // These are real RAEP/TOML errors, not missing credentials or the
    // occupied listener. Neither failure may produce a Ready announcement.
    let excessive = i64::try_from(Semaphore::MAX_PERMITS.checked_add(1).ok_or("permits")?)?;
    for (limits, expected) in [
        (format!("effect_tasks = {excessive}"), "invalid RAEP limits"),
        ("replay_events = 0".into(), "bounded typed configuration"),
        ("unknown_limit = 1".into(), "bounded typed configuration"),
    ] {
        configure(
            &config,
            occupied.local_addr()?,
            upstream.local_addr()?,
            &limits,
        )?;
        let (mut child, first) = startup::launch(&mut daemon(&config))?;
        assert!(
            first.contains(expected) && !first.contains("ready"),
            "{first}"
        );
        child.wait_failed()?;
    }

    // This starts the actual default Memory profile and negotiates with its
    // official client. Neither an HTTP 200 nor an arbitrary PID is the oracle.
    configure(
        &config,
        "127.0.0.1:0".parse()?,
        upstream.local_addr()?,
        "effect_tasks = 3\nreplay_events = 19",
    )?;
    let (_child, ready) =
        startup::launch(daemon(&config).env("FIXTURE_API_KEY", "local-fixture-only"))?;
    let origin = ready
        .trim()
        .strip_prefix("northd: ready ")
        .ok_or("missing ready")?;
    let endpoint = Endpoint::new(origin, TOKEN)?;
    let offer = Negotiate {
        client: ClientId::generate(),
        capabilities: vec![],
    };
    let mut client = tokio::time::timeout(Duration::from_secs(5), async {
        let carrier = endpoint.websocket().await?;
        Ok::<_, Box<dyn Error>>(Client::connect(carrier, offer, 4).await?)
    })
    .await??;
    assert_eq!(client.handshake().hello.limits.replay_buffer_events, 19);
    tokio::time::timeout(Duration::from_secs(5), client.shutdown()).await??;
    assert!(matches!(upstream.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock));
    Ok(())
}
