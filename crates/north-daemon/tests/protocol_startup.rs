//! Readiness is an assembled authenticated RAEP carrier, not a bound socket.
#![cfg(target_os = "linux")]

mod startup;
use startup::protocol::{configure, daemon};

use north_domain::{
    AdvertisedCapability, AttachAccess, AttachRequest, AttachmentId, Control, DetachRequest,
    DiscoverRequest, Domain, Envelope, ErrorCode, ExtensionName, ExtensionResourceRef, Frame,
    FrameId, InvocationId, NorthSessionTarget, Request, ResourceId, ResourceRef, ResourceRequest,
    Response, SessionTarget, StandardCapability, StandardErrorCode,
};
use raep_client::{Carrier, Client};
use raep_net::Endpoint;
use raep_types::{ClientId, Negotiate};
use std::{error::Error, net::TcpListener, time::Duration};
use tokio::sync::Semaphore;

type Check<T = ()> = Result<T, Box<dyn Error>>;
const TOKEN: &str = "north-fixture-only-protocol-bearer-00001";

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
        configure(&config, occupied.local_addr()?, &limits)?;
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
        "effect_tasks = 3\nreplay_events = 19",
    )?;
    let (_child, ready) = startup::launch(&mut daemon(&config))?;
    let origin = ready
        .trim()
        .strip_prefix("northd: ready ")
        .ok_or("missing ready")?;
    let endpoint = Endpoint::new(origin, TOKEN)?;
    let offer = Negotiate {
        client: ClientId::generate(),
        domain: north_domain::NorthDomain::identity().unwrap(),
        capabilities: vec![],
    };
    let mut client = tokio::time::timeout(Duration::from_secs(5), async {
        let carrier = endpoint.websocket::<north_domain::NorthDomain>().await?;
        Ok::<_, Box<dyn Error>>(Client::connect(carrier, offer, 4).await?)
    })
    .await??;
    assert_eq!(client.handshake().hello.limits.replay_buffer_events, 19);
    assert!(
        !client
            .handshake()
            .hello
            .capabilities
            .contains(&AdvertisedCapability::Known(
                StandardCapability::Presentation
            ))
    );
    assert!(
        !client
            .handshake()
            .welcome
            .capabilities
            .contains(StandardCapability::Presentation)
    );
    service_session_round_trip(&mut client).await?;
    tokio::time::timeout(Duration::from_secs(5), client.shutdown()).await??;
    raw_peer_presentation_rejected(&endpoint).await?;

    Ok(())
}

/// A peer that bypasses client-side negotiation checks still gets an
/// explicit protocol rejection from the server.
async fn raw_peer_presentation_rejected(endpoint: &Endpoint) -> Check {
    let mut carrier = endpoint.websocket::<north_domain::NorthDomain>().await?;
    let Some(Frame::Control(Envelope {
        message: Control::Hello(hello),
        ..
    })) = carrier.recv().await?
    else {
        return Err("missing raw hello".into());
    };
    assert!(!hello.capabilities.contains(&AdvertisedCapability::Known(
        StandardCapability::Presentation
    )));
    carrier
        .send(
            Envelope::new(
                FrameId::generate(),
                0,
                (),
                Control::Negotiate(Negotiate {
                    client: ClientId::generate(),
                    domain: north_domain::NorthDomain::identity()?,
                    capabilities: vec![],
                }),
            )
            .into(),
        )
        .await?;
    let Some(Frame::Control(Envelope {
        message: Control::Welcome(welcome),
        ..
    })) = carrier.recv().await?
    else {
        return Err("missing raw welcome".into());
    };
    assert!(
        !welcome
            .capabilities
            .contains(StandardCapability::Presentation)
    );
    carrier
        .send(
            Envelope::new(
                FrameId::generate(),
                0,
                (),
                Request::Presentation(ResourceRequest {
                    attachment: AttachmentId::generate(),
                    resource: ResourceRef::Server,
                }),
            )
            .into(),
        )
        .await?;
    let Some(Frame::Response(rejected)) = carrier.recv().await? else {
        return Err("missing raw rejection".into());
    };
    assert!(matches!(
        rejected.message,
        Response::Rejected(error)
            if error.code == ErrorCode::Standard(StandardErrorCode::CapabilityRequired)
    ));
    carrier.shutdown().await?;
    Ok(())
}

/// Discovery, service-session creation without any agent, and close,
/// over the negotiated client.
#[allow(
    clippy::too_many_lines,
    reason = "one sequential protocol round trip covers discovery, service and extension session paths"
)]
async fn service_session_round_trip(
    client: &mut Client<
        north_domain::NorthDomain,
        raep_net::NetworkCarrier<north_domain::NorthDomain>,
    >,
) -> Check {
    let discovery_id = client
        .send(Envelope::new(
            FrameId::generate(),
            0,
            (),
            Request::Discover(DiscoverRequest {}),
        ))
        .await?;
    let Frame::Response(discovery) = client.receive().await?.ok_or("missing discovery")?.frame
    else {
        return Err("not a response: discovery".into());
    };
    assert_eq!(discovery.header.metadata.request, discovery_id);
    let Response::Discovery(catalog) = discovery.message else {
        return Err("missing discovery result".into());
    };
    assert_eq!(catalog.agents.len(), 0);
    assert_eq!(catalog.operations.len(), 0);
    let attach_id = client
        .send(Envelope::new(
            FrameId::generate(),
            0,
            (),
            Request::Attach(AttachRequest {
                after: None,
                target: SessionTarget::Create(NorthSessionTarget::Service),
                access: AttachAccess::AcquireController,
                invocation: InvocationId::generate(),
            }),
        ))
        .await?;
    let Frame::Response(attach) = client.receive().await?.ok_or("missing attach")?.frame else {
        return Err("not a response: service-attach".into());
    };
    assert_eq!(attach.header.metadata.request, attach_id);
    let Response::Attached(binding) = attach.message else {
        return Err("missing service session".into());
    };
    let detach = client
        .send(Envelope::new(
            FrameId::generate(),
            0,
            (),
            Request::Detach(DetachRequest {
                attachment: binding.attachment.clone(),
            }),
        ))
        .await?;
    // The removed binding's WebSocket reader can finish before the Detach
    // reply. Its independent interruption notice neither answers the request
    // nor changes the result (same ordering documented in raep-net's
    // scoped_create witness).
    let mut frame = client.receive().await?.ok_or("missing detach")?.frame;
    if let Frame::Control(Envelope {
        message: Control::DeliveryInterrupted(notice),
        ..
    }) = &frame
        && notice.attachment == binding.attachment
    {
        frame = client.receive().await?.ok_or("missing detach")?.frame;
    }
    let Frame::Response(detached) = frame else {
        return Err(format!("not a response: service-detach: {frame:?}").into());
    };
    assert_eq!(detached.header.metadata.request, detach);
    assert!(matches!(detached.message, Response::Detached(_)));

    // Extension-targeted sessions are supported end to end on the same
    // governed path: authorization, identity keys and creation.
    let attach_id = client
        .send(Envelope::new(
            FrameId::generate(),
            0,
            (),
            Request::Attach(AttachRequest {
                after: None,
                target: SessionTarget::Create(NorthSessionTarget::Extension(
                    ExtensionResourceRef {
                        kind: ExtensionName::new("north.test")?,
                        id: ResourceId::new("resource-1")?,
                    },
                )),
                access: AttachAccess::AcquireController,
                invocation: InvocationId::generate(),
            }),
        ))
        .await?;
    let Frame::Response(attach) = client.receive().await?.ok_or("missing attach")?.frame else {
        return Err("not a response: extension-attach".into());
    };
    assert_eq!(attach.header.metadata.request, attach_id);
    let Response::Attached(binding) = attach.message else {
        return Err("missing extension session".into());
    };
    let close = client
        .send(Envelope::new(
            FrameId::generate(),
            0,
            (),
            Request::Close(north_domain::CloseRequest {
                attachment: binding.attachment,
                invocation: InvocationId::generate(),
            }),
        ))
        .await?;
    let Frame::Response(closed) = client.receive().await?.ok_or("missing close")?.frame else {
        return Err("not a response: extension-close".into());
    };
    assert_eq!(closed.header.metadata.request, close);
    assert!(matches!(closed.message, Response::Closed(_)));
    Ok(())
}
