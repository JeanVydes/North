//! End-to-end integration tests for opt-in browser session cookie auth in `north-daemon`.
#![cfg(target_os = "linux")]

#[path = "operations/idle.rs"]
mod idle;
#[path = "cookie_auth_daemon/support.rs"]
mod support;

use futures_util::{SinkExt, StreamExt};
use idle::Idle;
use norte_core::{GenerationCapabilities, ModelId, ModelRef, ProviderId};
use north_daemon::{
    CookieSecurity, CookieSessionPolicy, DEFAULT_COOKIE_NAME, run, run_with_cookies,
};
use north_domain::{
    AttachAccess, AttachRequest, ClientId, Control, DiscoverRequest, Domain, Envelope, Frame,
    FrameId, InvocationId, Negotiate, NorthDomain, NorthSessionTarget, Request, Response,
    SessionTarget,
};
use north_operation_api::OperationRegistry;
use std::{net::SocketAddr, num::NonZeroUsize, time::Duration};
use support::{
    Check, ORIGIN, TOKEN, allow_discover, cookie_pair_from_headers, raw_http, settings,
    setup_agents, ws_cookie_request,
};
use tokio::net::TcpListener;
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Message, protocol::frame::coding::CloseCode},
};
use tokio_util::sync::CancellationToken;

async fn verify_http_guards_and_mint(addr: SocketAddr) -> Check<String> {
    let bearer = format!("Bearer {TOKEN}");
    let (status, _, _) = raw_http(
        addr,
        "POST",
        "/raep/v3/commands",
        &[("Authorization", &bearer)],
    )
    .await?;
    assert_eq!(status, 404);
    let (status, _, _) = raw_http(
        addr,
        "POST",
        "/raep/v3/session?extra=1",
        &[("Authorization", &bearer)],
    )
    .await?;
    assert_eq!(status, 404);
    let (status, _, _) = raw_http(
        addr,
        "POST",
        "/raep/v3/session",
        &[
            ("Authorization", &bearer),
            ("Origin", "http://evil.example"),
        ],
    )
    .await?;
    assert_eq!(status, 403);
    let (status, _, _) = raw_http(addr, "POST", "/raep/v3/session", &[("Origin", ORIGIN)]).await?;
    assert_eq!(status, 401);
    let (status, head, body) = raw_http(
        addr,
        "POST",
        "/raep/v3/session",
        &[("Authorization", &bearer), ("Origin", ORIGIN)],
    )
    .await?;
    assert_eq!(status, 201, "head={head} body={body}");
    let (cookie, raw_set_cookie) = cookie_pair_from_headers(&head)?;
    assert!(raw_set_cookie.contains("HttpOnly"), "{raw_set_cookie}");
    assert!(
        raw_set_cookie.contains("SameSite=Strict"),
        "{raw_set_cookie}"
    );
    assert!(raw_set_cookie.contains("Path=/raep/v3"), "{raw_set_cookie}");
    assert!(cookie.starts_with(&format!("{DEFAULT_COOKIE_NAME}=")));
    Ok(cookie)
}

async fn recv_frame<S>(ws: &mut S) -> Check<Frame>
where
    S: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    let Some(Ok(Message::Text(raw))) = ws.next().await else {
        return Err("missing text frame".into());
    };
    Ok(serde_json::from_str(&raw)?)
}

async fn exercise_cookie_flow(addr: SocketAddr) -> Check {
    let cookie = verify_http_guards_and_mint(addr).await?;
    let bad_req = ws_cookie_request(addr, &cookie, "http://evil.example")?;
    let Err(tokio_tungstenite::tungstenite::Error::Http(resp)) = connect_async(bad_req).await
    else {
        return Err("expected HTTP 403 for wrong Origin WebSocket upgrade".into());
    };
    assert_eq!(resp.status(), 403);

    let (mut ws, _) = connect_async(ws_cookie_request(addr, &cookie, ORIGIN)?).await?;
    assert!(matches!(
        recv_frame(&mut ws).await?,
        Frame::Control(Envelope {
            message: Control::Hello(_),
            ..
        })
    ));
    let negotiate = Frame::Control(Envelope::new(
        FrameId::generate(),
        0,
        (),
        Control::Negotiate(Negotiate {
            client: ClientId::generate(),
            domain: NorthDomain::identity()?,
            capabilities: Vec::new(),
        }),
    ));
    ws.send(Message::Text(serde_json::to_string(&negotiate)?.into()))
        .await?;
    assert!(matches!(
        recv_frame(&mut ws).await?,
        Frame::Control(Envelope {
            message: Control::Welcome(_),
            ..
        })
    ));
    let discover = Frame::Request(Envelope::new(
        FrameId::generate(),
        0,
        (),
        Request::Discover(DiscoverRequest {}),
    ));
    ws.send(Message::Text(serde_json::to_string(&discover)?.into()))
        .await?;
    let Frame::Response(resp) = recv_frame(&mut ws).await? else {
        return Err("expected response frame".into());
    };
    let Response::Discovery(catalog) = resp.message else {
        return Err("expected discovery catalog".into());
    };
    let [agent] = catalog.agents.as_slice() else {
        return Err("expected one agent".into());
    };
    let attach = Frame::Request(Envelope::new(
        FrameId::generate(),
        0,
        (),
        Request::Attach(AttachRequest {
            target: SessionTarget::Create(NorthSessionTarget::Agent(agent.agent.id.clone())),
            access: AttachAccess::AcquireController,
            invocation: InvocationId::generate(),
            after: None,
        }),
    ));
    ws.send(Message::Text(serde_json::to_string(&attach)?.into()))
        .await?;
    assert!(matches!(
        recv_frame(&mut ws).await?,
        Frame::Response(Envelope {
            message: Response::Attached(_),
            ..
        })
    ));

    let (status, _, _) = raw_http(
        addr,
        "DELETE",
        "/raep/v3/session",
        &[("Cookie", &cookie), ("Origin", ORIGIN)],
    )
    .await?;
    assert_eq!(status, 204);
    let close_code = loop {
        match ws.next().await {
            Some(Ok(Message::Close(Some(frame)))) => break frame.code,
            Some(Ok(_)) => {}
            other => return Err(format!("expected close 4001, got {other:?}").into()),
        }
    };
    assert_eq!(close_code, CloseCode::Library(4001));
    let Err(tokio_tungstenite::tungstenite::Error::Http(resp)) =
        connect_async(ws_cookie_request(addr, &cookie, ORIGIN)?).await
    else {
        return Err("expected HTTP 401 after logout".into());
    };
    assert_eq!(resp.status(), 401);
    Ok(())
}

#[tokio::test]
async fn daemon_supports_opt_in_cookie_sessions_with_live_revocation() -> Check {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    drop(listener);
    let policy = CookieSessionPolicy::new(
        DEFAULT_COOKIE_NAME,
        [ORIGIN.to_owned()],
        CookieSecurity::LoopbackHttp,
        NonZeroUsize::new(4).ok_or("nonzero")?,
        Duration::from_secs(60),
    )?;
    let stop = CancellationToken::new();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let model = ModelRef::new(ProviderId::new("fixture")?, ModelId::new("idle")?);
    let server = run_with_cookies(
        settings(addr)?,
        north_store_memory::Memory::new(),
        Idle(model, GenerationCapabilities::default()),
        [0; 32],
        setup_agents()?,
        Some(policy),
        stop.clone().cancelled_owned(),
        move |_| {
            ready_tx.send(()).map_err(|()| "ready closed")?;
            Ok((OperationRegistry::new(1, 1024, 1024), allow_discover))
        },
    );
    let client = async {
        let res = tokio::time::timeout(Duration::from_secs(5), async {
            ready_rx.await?;
            exercise_cookie_flow(addr).await
        })
        .await;
        stop.cancel();
        res
    };
    let (server, client) = Box::pin(tokio::time::timeout(Duration::from_secs(15), async {
        tokio::join!(server, client)
    }))
    .await?;
    server?;
    client??;
    Ok(())
}

#[tokio::test]
async fn stock_daemon_keeps_session_endpoint_disabled() -> Check {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    drop(listener);
    let stop = CancellationToken::new();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let model = ModelRef::new(ProviderId::new("fixture")?, ModelId::new("idle")?);
    let server = run(
        settings(addr)?,
        north_store_memory::Memory::new(),
        Idle(model, GenerationCapabilities::default()),
        [0; 32],
        setup_agents()?,
        stop.clone().cancelled_owned(),
        move |_| {
            ready_tx.send(()).map_err(|()| "ready closed")?;
            Ok((OperationRegistry::new(1, 1024, 1024), allow_discover))
        },
    );
    let client = async {
        let res = tokio::time::timeout(Duration::from_secs(5), async {
            ready_rx.await?;
            raw_http(
                addr,
                "POST",
                "/raep/v3/session",
                &[
                    ("Authorization", &format!("Bearer {TOKEN}")),
                    ("Origin", ORIGIN),
                ],
            )
            .await
        })
        .await;
        stop.cancel();
        res
    };
    let (server, client) = Box::pin(tokio::time::timeout(Duration::from_secs(15), async {
        tokio::join!(server, client)
    }))
    .await?;
    server?;
    let (status, _, _) = client??;
    assert_eq!(status, 404);
    Ok(())
}
