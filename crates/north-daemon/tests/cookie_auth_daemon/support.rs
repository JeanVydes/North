//! Shared HTTP and WebSocket helpers for `cookie_auth_daemon` integration tests.
use north_daemon::RuntimeSettings;
use north_domain::{Scope, StandardScope};
use north_operation_api::ScopeCheck;
use north_runtime::{Owner, PrincipalId, ScopeId};
use std::{fmt::Write, net::SocketAddr, num::NonZeroUsize, sync::Arc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

pub type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;
pub const TOKEN: &str = "north-cookie-daemon-fixture-token-0001";
pub const ORIGIN: &str = "http://127.0.0.1:5173";

pub async fn raw_http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> Check<(u16, String, String)> {
    let mut stream = TcpStream::connect(addr).await?;
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    for (k, v) in headers {
        writeln!(req, "{k}: {v}\r")?;
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).await?;
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await?;
    let text = String::from_utf8(buf)?;
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status: u16 = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .ok_or("missing HTTP status")?
        .parse()?;
    Ok((status, head.to_owned(), body.to_owned()))
}

pub fn cookie_pair_from_headers(head: &str) -> Check<(String, String)> {
    let line = head
        .lines()
        .find(|l| l.to_ascii_lowercase().starts_with("set-cookie:"))
        .ok_or("missing set-cookie header")?;
    let value = line
        .split_once(':')
        .ok_or("malformed set-cookie")?
        .1
        .trim()
        .to_owned();
    let pair = value
        .split(';')
        .next()
        .ok_or("empty set-cookie")?
        .trim()
        .to_owned();
    Ok((pair, value))
}

pub fn setup_agents() -> Check<Arc<dyn north_agents::AgentRegistry>> {
    let dir = tempfile::tempdir()?;
    std::fs::create_dir_all(dir.path().join("agents"))?;
    std::fs::write(
        dir.path().join("agents/north.toml"),
        "id = \"north\"\nname = \"North\"\n[instructions]\ntext = \"fixture\"\n",
    )?;
    Ok(north_agents::load_registry(dir.path())?)
}

pub fn settings(listen: SocketAddr) -> Check<RuntimeSettings> {
    Ok(RuntimeSettings {
        listen,
        bearer: TOKEN.into(),
        owner: Owner::new(PrincipalId::new("owner")?, ScopeId::new("local")?),
        parallelism: NonZeroUsize::MIN,
        recovery_bound: NonZeroUsize::MIN,
    })
}

pub fn allow_discover(check: &ScopeCheck) -> bool {
    matches!(check.scope, Scope::Standard(StandardScope::Discover))
}

pub fn ws_cookie_request(
    addr: SocketAddr,
    cookie: &str,
    origin: &str,
) -> Check<tokio_tungstenite::tungstenite::handshake::client::Request> {
    let mut req = format!("ws://{addr}/raep/v3/ws").into_client_request()?;
    req.headers_mut()
        .insert("sec-websocket-protocol", "raep.v3".parse()?);
    req.headers_mut().insert("cookie", cookie.parse()?);
    req.headers_mut().insert("origin", origin.parse()?);
    Ok(req)
}
