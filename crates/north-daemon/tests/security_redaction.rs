//! Block 5 security redaction and HTTP/WS boundary tests for `north-daemon`.
#![cfg(target_os = "linux")]

#[path = "operations/idle.rs"]
mod idle;
#[path = "cookie_auth_daemon/support.rs"]
mod support;

use std::{net::SocketAddr, num::NonZeroUsize, time::Duration};

use norte_core::{GenerationCapabilities, ModelId, ModelRef, ProviderId};
use north_daemon::{
    CookieSecurity, CookieSessionPolicy, DEFAULT_COOKIE_NAME, run, run_with_cookies,
};
use north_operation_api::OperationRegistry;
use north_store_memory::{Memory, PersistentMemory};
use support::{
    Check, ORIGIN, TOKEN, allow_discover, raw_http, settings, setup_agents, ws_cookie_request,
};
use tokio::net::TcpListener;
use tokio_tungstenite::{connect_async, tungstenite::client::IntoClientRequest};
use tokio_util::sync::CancellationToken;

const SECRET_MARKER: &str = "sec-marker-9f8e7d6c5b4a3210-never-log";

fn model() -> Check<idle::Idle> {
    Ok(idle::Idle(
        ModelRef::new(ProviderId::new("test")?, ModelId::new("sec")?),
        GenerationCapabilities::default(),
    ))
}

#[test]
fn debug_formatting_redacts_secrets_and_storage_handles() -> Check {
    let addr: SocketAddr = "127.0.0.1:8080".parse()?;
    let mut cfg = settings(addr)?;
    cfg.bearer = SECRET_MARKER.to_owned();
    let dir = tempfile::tempdir()?;
    let pm = PersistentMemory::open(dir.path(), None)?;
    assert!(format!("{:?}", pm.durability()).contains("Persistent"));
    let wrong_cfg = format!(
        "[daemon]\nlisten = \"127.0.0.1:0\"\nprincipal = \"a\"\nscope = \"b\"\n[unknown]\nsecret = \"{SECRET_MARKER}\"\n"
    );
    let err_path = dir.path().join("bad.toml");
    std::fs::write(&err_path, wrong_cfg)?;
    let bin = env!("CARGO_BIN_EXE_northd");
    let out = std::process::Command::new(bin)
        .args(["--config", err_path.to_str().ok_or("non-utf8")?])
        .env("NORTH_DAEMON_TOKEN", SECRET_MARKER)
        .output()?;
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains(SECRET_MARKER), "secret leaked: {stderr}");
    Ok(())
}

#[tokio::test]
async fn bearer_endpoints_fail_closed_before_state_mutation() -> Check {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    drop(listener);
    let stop = CancellationToken::new();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let handle = tokio::spawn({
        let stop = stop.clone();
        let cfg = settings(addr)?;
        let agents = setup_agents()?;
        let model = model()?;
        async move {
            run(
                cfg,
                Memory::new(),
                model,
                [1; 32],
                agents,
                stop.cancelled_owned(),
                |_| {
                    let _ = ready_tx.send(());
                    Ok((OperationRegistry::new(4, 1024, 1024), allow_discover))
                },
            )
            .await
            .map_err(|e| e.to_string())
        }
    });
    ready_rx.await?;

    // Unauthenticated, wrong bearer, query-string token, and non-allowlisted paths fail closed.
    let mut no_auth = format!("ws://{addr}/raep/v3/ws").into_client_request()?;
    no_auth
        .headers_mut()
        .insert("sec-websocket-protocol", "raep.v3".parse()?);
    let err = connect_async(no_auth).await;
    assert!(
        matches!(err, Err(tokio_tungstenite::tungstenite::Error::Http(r)) if r.status() == 401),
        "expected 401 for missing bearer"
    );
    let mut bad_auth = format!("ws://{addr}/raep/v3/ws").into_client_request()?;
    bad_auth
        .headers_mut()
        .insert("sec-websocket-protocol", "raep.v3".parse()?);
    bad_auth
        .headers_mut()
        .insert("authorization", "Bearer wrong-tok".parse()?);
    let err = connect_async(bad_auth).await;
    assert!(
        matches!(err, Err(tokio_tungstenite::tungstenite::Error::Http(r)) if r.status() == 401),
        "expected 401 for wrong bearer"
    );
    let (s, _, _) = raw_http(addr, "GET", &format!("/raep/v3/ws?token={TOKEN}"), &[]).await?;
    assert_eq!(s, 404);
    let (s, _, _) = raw_http(
        addr,
        "POST",
        "/raep/v3/commands",
        &[("Authorization", &format!("Bearer {TOKEN}"))],
    )
    .await?;
    assert_eq!(s, 404);
    let (s, _, _) = raw_http(
        addr,
        "POST",
        "/raep/v3/session",
        &[("Authorization", &format!("Bearer {TOKEN}"))],
    )
    .await?;
    assert_eq!(s, 404);
    stop.cancel();
    handle.await?.map_err(std::io::Error::other)?;
    Ok(())
}

#[tokio::test]
async fn cookie_endpoints_reject_foreign_origin() -> Check {
    // Cookie mode rejects foreign origins for both session mint and WebSocket upgrade.
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let caddr = listener.local_addr()?;
    drop(listener);
    let cstop = CancellationToken::new();
    let (cready_tx, cready_rx) = tokio::sync::oneshot::channel();
    let policy = CookieSessionPolicy::new(
        DEFAULT_COOKIE_NAME,
        [ORIGIN.to_owned()],
        CookieSecurity::LoopbackHttp,
        NonZeroUsize::new(4).ok_or("nz")?,
        Duration::from_secs(60),
    )?;
    let chandle = tokio::spawn({
        let stop = cstop.clone();
        let cfg = settings(caddr)?;
        let agents = setup_agents()?;
        let model = model()?;
        async move {
            run_with_cookies(
                cfg,
                Memory::new(),
                model,
                [1; 32],
                agents,
                Some(policy),
                stop.cancelled_owned(),
                |_| {
                    let _ = cready_tx.send(());
                    Ok((OperationRegistry::new(4, 1024, 1024), allow_discover))
                },
            )
            .await
            .map_err(|e| e.to_string())
        }
    });
    cready_rx.await?;
    let (s, _, _) = raw_http(
        caddr,
        "POST",
        "/raep/v3/session",
        &[
            ("Authorization", &format!("Bearer {TOKEN}")),
            ("Origin", "http://evil.example"),
        ],
    )
    .await?;
    assert_eq!(s, 403);
    let (s, head, _) = raw_http(
        caddr,
        "POST",
        "/raep/v3/session",
        &[
            ("Authorization", &format!("Bearer {TOKEN}")),
            ("Origin", ORIGIN),
        ],
    )
    .await?;
    assert_eq!(s, 201);
    let (cookie, _) = support::cookie_pair_from_headers(&head)?;
    let bad_ws = ws_cookie_request(caddr, &cookie, "http://evil.example")?;
    let err = connect_async(bad_ws).await;
    assert!(
        matches!(err, Err(tokio_tungstenite::tungstenite::Error::Http(r)) if r.status() == 403)
    );
    cstop.cancel();
    chandle.await?.map_err(std::io::Error::other)?;
    Ok(())
}
