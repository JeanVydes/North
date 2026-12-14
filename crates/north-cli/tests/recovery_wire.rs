//! One process per role. The parent alone compares public records and counts calls.
//! Acknowledging a prefix is distinct from applying it and from closing a session.

#[path = "recovery_wire/trace.rs"]
mod trace;

use raep_client::{Client, Correlated, Delivery, Processed};
use raep_net::{Endpoint, NetworkCarrier, NetworkError};
use raep_types::{
    AttachAccess, AttachMode, AttachRequest, Attachment, ClientId, Content, ContentPart, Control,
    DetachRequest, DiscoverRequest, Envelope, ErrorCode, Frame, FrameId, InvocationId, Message,
    MessageId, Negotiate, Request, Response, SessionId, SessionTarget, StandardErrorCode,
    SubmitRequest,
};
use std::{
    collections::VecDeque,
    env,
    error::Error,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

type Peer = Client<NetworkCarrier>;
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const WINDOW: usize = 16;

enum Role {
    Denied,
    Produce,
    Replay(SessionId),
    Expired(SessionId),
}

fn role() -> Result<Role> {
    let session = env::var("NORTH_TEST_RECOVERY_SESSION");
    match env::var("NORTH_TEST_RECOVERY_PHASE")?.as_str() {
        "denied" if session == Err(env::VarError::NotPresent) => Ok(Role::Denied),
        "produce" if session == Err(env::VarError::NotPresent) => Ok(Role::Produce),
        "replay" => Ok(Role::Replay(SessionId::new(session?)?)),
        "expired" => Ok(Role::Expired(SessionId::new(session?)?)),
        _ => Err("invalid process role or unexpected producer session".into()),
    }
}

fn timestamp() -> Result<i64> {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH)?;
    Ok(elapsed.as_millis().try_into()?)
}

async fn next(peer: &mut Peer) -> Result<Processed> {
    for _ in 0..WINDOW {
        let item = peer.receive().await?.ok_or("unexpected disconnect")?;
        if !matches!(&item.frame, Frame::Control(frame) if matches!(frame.message, Control::Heartbeat(_)))
        {
            return Ok(item);
        }
    }
    Err("no progress".into())
}

async fn exchange(
    peer: &mut Peer,
    message: Request,
    early: &mut VecDeque<Processed>,
) -> Result<(Response, Delivery)> {
    // A final reader pull can lose authority after Detach takes effect but
    // before the WS owner emits its reply. Permit exactly one such notice;
    // never count it as the reply or as proof of successful application.
    let mut retiring = match &message {
        Request::Detach(detach) if peer.cursor().is_some() => Some(detach.attachment.clone()),
        _ => None,
    };
    let frame = Envelope::new(FrameId::generate(), timestamp()?, (), message);
    let id = peer.send(frame).await?;
    while early.len() < WINDOW {
        let item = next(peer).await?;
        if matches!(item.frame, Frame::Event(_)) {
            early.push_back(item);
            continue;
        }
        if let Frame::Control(control) = &item.frame
            && let Control::DeliveryInterrupted(notice) = &control.message
            && item.delivery == Delivery::Interrupted
            && retiring.take().as_ref() == Some(&notice.attachment)
            && notice.error.code == ErrorCode::Standard(StandardErrorCode::Forbidden)
            && notice.error.replay_gap.is_none()
        {
            continue;
        }
        if let (Frame::Response(reply), Correlated::Answer { request, answer }) =
            (item.frame, item.correlation)
        {
            assert_eq!(request, id);
            assert_eq!(answer, reply.header.id);
            return Ok((reply.message, item.delivery));
        }
        return Err("uncorrelated reply".into());
    }
    Err("too many observations before reply".into())
}

async fn call(peer: &mut Peer, message: Request) -> Result<(Response, Delivery)> {
    let mut early = VecDeque::new();
    let result = exchange(peer, message, &mut early).await?;
    assert!(early.is_empty(), "unexpected event before reply");
    Ok(result)
}

async fn attach(
    peer: &mut Peer,
    target: SessionTarget,
    access: AttachAccess,
) -> Result<(Response, Delivery)> {
    assert!(peer.attachment().is_none() && peer.cursor().is_none());
    let request = AttachRequest {
        target,
        access,
        invocation: InvocationId::generate(),
        after: None,
    };
    call(peer, Request::Attach(request)).await
}

async fn detach(peer: &mut Peer, binding: Attachment) -> Result<()> {
    let request = Request::Detach(DetachRequest {
        attachment: binding.attachment.clone(),
    });
    assert_eq!(
        call(peer, request).await?,
        (
            Response::Detached(binding.attachment),
            Delivery::Unsequenced
        )
    );
    assert!(peer.attachment().is_none());
    Ok(())
}

async fn produce(peer: &mut Peer) -> Result<()> {
    let (Response::Discovery(catalog), Delivery::Unsequenced) =
        call(peer, Request::Discover(DiscoverRequest {})).await?
    else {
        return Err("discovery failed".into());
    };
    let [agent] = catalog.agents.as_slice() else {
        return Err("expected one agent".into());
    };
    let target = SessionTarget::Create(agent.id.clone());
    let (Response::Attached(binding), Delivery::Unsequenced) =
        attach(peer, target, AttachAccess::AcquireController).await?
    else {
        return Err("creation failed".into());
    };
    assert_eq!(binding.mode, AttachMode::Controller);
    assert!(binding.high_water.is_none());
    let submit = Request::Submit(SubmitRequest {
        attachment: binding.attachment.clone(),
        invocation: InvocationId::generate(),
        message: Message {
            id: MessageId::generate(),
            content: Content::new(vec![ContentPart::Text("replay witness".into())])?,
        },
    });
    let mut early = VecDeque::new();
    let (Response::Accepted(receipt), Delivery::Unsequenced) =
        exchange(peer, submit, &mut early).await?
    else {
        return Err("submission failed".into());
    };
    trace::apply(peer, &binding, Some(receipt.execution), early).await?;
    // Intentionally no ACK. Registration ends, not the session.
    detach(peer, binding).await
}

async fn replay(peer: &mut Peer, session: SessionId) -> Result<()> {
    let target = SessionTarget::Existing(session.clone());
    let (Response::Attached(binding), Delivery::Unsequenced) =
        attach(peer, target, AttachAccess::Observe).await?
    else {
        return Err("fresh observer rejected".into());
    };
    assert_eq!(binding.session, session);
    assert_eq!(binding.mode, AttachMode::Observer);
    assert!(binding.high_water.is_some() && peer.cursor().is_none());
    trace::apply(peer, &binding, None, VecDeque::new()).await?;
    peer.acknowledge_confirmed(timestamp()?)
        .await?
        .ok_or("missing terminal ACK")?;
    detach(peer, binding).await
}

async fn expired(peer: &mut Peer, session: SessionId) -> Result<()> {
    let target = SessionTarget::Existing(session);
    let (Response::Rejected(error), Delivery::ReplayExpired { resume_from: 0 }) =
        attach(peer, target, AttachAccess::Observe).await?
    else {
        return Err("expected correlated gap from origin".into());
    };
    assert_eq!(
        error.code,
        ErrorCode::Standard(StandardErrorCode::ReplayUnavailable)
    );
    let gap = error.replay_gap.ok_or("missing gap metadata")?;
    assert!(gap.earliest.is_none());
    assert!(peer.attachment().is_none() && peer.cursor().is_none());
    let high = gap
        .high_water
        .ok_or("empty stream is not evidence of eviction")?;
    println!("NORTH_GAP={}:{}", gap.stream, high.get());
    println!("NORTH_EXPIRED=confirmed");
    Ok(())
}

async fn witness(endpoint: &Endpoint, role: Role) -> Result<()> {
    let carrier = endpoint.websocket().await;
    if matches!(role, Role::Denied) {
        if !matches!(carrier, Err(NetworkError::Status(401))) {
            return Err("expected unauthorized upgrade".into());
        }
        println!("NORTH_DENIED=401");
        return Ok(());
    }
    let offer = Negotiate {
        client: ClientId::generate(),
        capabilities: vec![],
    };
    let mut peer = Client::connect(carrier?, offer, WINDOW).await?;
    match role {
        Role::Denied => return Err("unexpected authenticated peer".into()),
        Role::Produce => produce(&mut peer).await?,
        Role::Replay(session) => replay(&mut peer, session).await?,
        Role::Expired(session) => expired(&mut peer, session).await?,
    }
    assert_eq!(peer.pending(), 0);
    peer.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "invoked in fresh processes by the isolated daemon and provider fixture"]
async fn recovery_over_real_daemon() -> Result<()> {
    let origin = env::var("NORTH_TEST_RECOVERY_ORIGIN")?;
    let bearer = env::var("NORTH_TEST_RECOVERY_BEARER")?;
    let endpoint = Endpoint::new(&origin, &bearer)?;
    tokio::time::timeout(Duration::from_secs(10), witness(&endpoint, role()?)).await?
}
