//! W12: only official RAEP messages cross this live daemon boundary.
//! Python owns the ephemeral daemon and independently counts provider requests.

use raep_client::{Client, Correlated, Delivery, MessageAssembler, Processed};
use raep_net::{Endpoint, NetworkCarrier};
use raep_types::{
    AgentId, AttachAccess, AttachMode, AttachRequest, Attachment, CapabilitySet, ClientId,
    CloseRequest, Content, ContentPart, Control, DiscoverRequest, Envelope, ErrorCode, Event,
    ExecutionId, ExecutionObservation, ExecutionOutcome, Frame, FrameId, Idempotency, InvocationId,
    InvocationMode, InvocationOutcome, InvokeRequest, Message, MessageId, Negotiate,
    OperationContractId, Request, ResourceKind, ResourceRef, Response, Scope, SessionTarget,
    SideEffect, StandardErrorCode, StandardScope, SubmitRequest,
};
use std::{
    collections::VecDeque,
    env,
    error::Error,
    num::NonZeroUsize,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

type Peer = Client<NetworkCarrier>;
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const WINDOW: usize = 16;

fn timestamp() -> Result<i64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .try_into()?)
}

async fn connect(endpoint: &Endpoint) -> Result<Peer> {
    let offer = Negotiate {
        client: ClientId::generate(),
        capabilities: vec![],
    };
    Ok(Client::connect(endpoint.websocket().await?, offer, WINDOW).await?)
}

async fn next(peer: &mut Peer) -> Result<Processed> {
    for _ in 0..WINDOW {
        let item = peer.receive().await?.ok_or("peer stopped")?;
        match (&item.frame, &item.delivery) {
            (Frame::Control(frame), Delivery::Unsequenced)
                if matches!(frame.message, Control::Heartbeat(_)) => {}
            (Frame::Response(_), Delivery::Unsequenced)
            | (Frame::Event(_), Delivery::Deliver { .. }) => return Ok(item),
            _ => return Err("unexpected delivery or gap".into()),
        }
    }
    Err("no progress".into())
}

async fn request(
    peer: &mut Peer,
    message: Request,
    early: &mut VecDeque<Processed>,
) -> Result<Response> {
    let frame = Envelope::new(FrameId::generate(), timestamp()?, (), message);
    let id = peer.send(frame).await?;
    while early.len() < WINDOW {
        let item = next(peer).await?;
        if matches!(item.frame, Frame::Event(_)) {
            early.push_back(item);
            continue;
        }
        if let (Frame::Response(answer), Correlated::Answer { request, .. }) =
            (item.frame, item.correlation)
        {
            assert_eq!(request, id);
            return Ok(answer.message);
        }
        return Err("uncorrelated reply".into());
    }
    Err("receipt did not arrive within the window".into())
}

async fn call(peer: &mut Peer, message: Request) -> Result<Response> {
    let mut early = VecDeque::new();
    let reply = request(peer, message, &mut early).await?;
    assert!(
        early.is_empty(),
        "unexpected observation outside submission"
    );
    Ok(reply)
}

async fn discover(peer: &mut Peer) -> Result<(AgentId, OperationContractId)> {
    let Response::Discovery(found) = call(peer, Request::Discover(DiscoverRequest {})).await?
    else {
        return Err("no discovery".into());
    };
    let [agent] = found.agents.as_slice() else {
        return Err("expected one agent".into());
    };
    let mut contracts = found.operations.iter().filter(|op| {
        op.id.name.as_str() == "north.execution.status" && op.id.version.as_str() == "1"
    });
    let op = contracts.next().ok_or("status v1 missing")?;
    assert!(contracts.next().is_none());
    assert_eq!(op.scope, Scope::Standard(StandardScope::Observe));
    assert_eq!(op.resources, [ResourceKind::Execution]);
    assert_eq!(op.requires, CapabilitySet::new());
    assert_eq!(op.side_effect, SideEffect::ReadOnly);
    assert_eq!(op.mode, InvocationMode::Immediate);
    assert_eq!(op.idempotency, Idempotency::None);
    Ok((agent.id.clone(), op.id.clone()))
}

async fn create(peer: &mut Peer, agent: AgentId) -> Result<Attachment> {
    let attach = Request::Attach(AttachRequest {
        target: SessionTarget::Create(agent),
        access: AttachAccess::AcquireController,
        invocation: InvocationId::generate(),
        after: None,
    });
    let Response::Attached(binding) = call(peer, attach).await? else {
        return Err("creation failed".into());
    };
    assert_eq!(binding.mode, AttachMode::Controller);
    assert!(binding.high_water.is_none());
    Ok(binding)
}

async fn submit(peer: &mut Peer, binding: &Attachment) -> Result<ExecutionId> {
    let submit = Request::Submit(SubmitRequest {
        attachment: binding.attachment.clone(),
        invocation: InvocationId::generate(),
        message: Message {
            id: MessageId::generate(),
            content: Content::new(vec![ContentPart::Text("status witness".into())])?,
        },
    });
    let mut early = VecDeque::new();
    let Response::Accepted(receipt) = request(peer, submit, &mut early).await? else {
        return Err("submission rejected".into());
    };
    finish(peer, binding, &receipt.execution, early).await?;
    Ok(receipt.execution)
}

async fn finish(
    peer: &mut Peer,
    binding: &Attachment,
    id: &ExecutionId,
    mut early: VecDeque<Processed>,
) -> Result<()> {
    let mut assembler = MessageAssembler::new(
        binding,
        None,
        NonZeroUsize::MIN,
        NonZeroUsize::new(1024).ok_or("limit")?,
    );
    let mut complete = false;
    for _ in 0..WINDOW {
        let item = match early.pop_front() {
            Some(queued) => queued,
            None => next(peer).await?,
        };
        let Frame::Event(frame) = &item.frame else {
            return Err("missing event".into());
        };
        assert_eq!(frame.message.execution(), Some(id));
        if let Some(message) = assembler.apply(&item)? {
            assert!(!complete);
            assert_eq!(
                message.value.content,
                Content::new(vec![ContentPart::Text("café 🧭".into())])?
            );
            complete = true;
        }
        if let Event::Execution(observed) = &frame.message
            && let ExecutionObservation::Lifecycle(state) = &observed.observation
            && let Some(outcome) = state.outcome()
        {
            assert!(matches!(outcome, ExecutionOutcome::Completed { .. }));
            assert!(complete && early.is_empty());
            peer.confirm_processed(&item)?;
            peer.acknowledge_confirmed(timestamp()?)
                .await?
                .ok_or("missing ACK")?;
            return Ok(());
        }
        peer.confirm_processed(&item)?;
    }
    Err("no terminal".into())
}

enum Fixture {
    Empty,
    Extra,
}

async fn invoke(
    peer: &mut Peer,
    binding: &Attachment,
    contract: &OperationContractId,
    execution: &ExecutionId,
    fixture: Fixture,
) -> Result<Response> {
    // Whole immutable boundary fixtures only. Never inspect an untyped field.
    let request = InvokeRequest {
        attachment: binding.attachment.clone(),
        invocation: InvocationId::generate(),
        contract: contract.clone(),
        resource: ResourceRef::Execution(execution.clone()),
        input: match fixture {
            Fixture::Empty => "{}".parse()?,
            Fixture::Extra => r#"{"extra":true}"#.parse()?,
        },
    };
    call(peer, Request::Invoke(request)).await
}

fn rejected(response: Response, expected: StandardErrorCode) -> Result<()> {
    let Response::Rejected(error) = response else {
        return Err("expected rejection".into());
    };
    assert_eq!(error.code, ErrorCode::Standard(expected));
    Ok(())
}

async fn close(peer: &mut Peer, binding: Attachment) -> Result<()> {
    let request = CloseRequest {
        attachment: binding.attachment,
        invocation: InvocationId::generate(),
    };
    assert_eq!(
        call(peer, Request::Close(request)).await?,
        Response::Closed(binding.session)
    );
    peer.shutdown().await?;
    Ok(())
}

async fn observe(peer: &mut Peer, controller: &Peer, first: &Attachment) -> Result<Attachment> {
    let after = controller.cursor().ok_or("no confirmed terminal")?;
    let attach = Request::Attach(AttachRequest {
        target: SessionTarget::Existing(first.session.clone()),
        access: AttachAccess::Observe,
        invocation: InvocationId::generate(),
        after: Some(after),
    });
    let Response::Attached(binding) = call(peer, attach).await? else {
        return Err("observer rejected".into());
    };
    assert_eq!(binding.mode, AttachMode::Observer);
    assert_eq!(binding.stream, first.stream);
    Ok(binding)
}

async fn witness(endpoint: &Endpoint) -> Result<()> {
    let mut a = connect(endpoint).await?;
    let (agent, contract) = discover(&mut a).await?;
    let first = create(&mut a, agent.clone()).await?;
    let id = submit(&mut a, &first).await?;
    // Start, two text deltas, settle. Usage is the provider's trailing snapshot.
    let expected = Response::Invoked(InvocationOutcome::Returned(
        r#"{"state":"completed","revision":4,"input_tokens":3,"output_tokens":2}"#.parse()?,
    ));
    assert_eq!(
        invoke(&mut a, &first, &contract, &id, Fixture::Empty).await?,
        expected
    );
    rejected(
        invoke(&mut a, &first, &contract, &id, Fixture::Extra).await?,
        StandardErrorCode::MalformedRequest,
    )?;
    let mut reader = connect(endpoint).await?;
    let view = observe(&mut reader, &a, &first).await?;
    let observed = invoke(&mut reader, &view, &contract, &id, Fixture::Empty).await?;
    assert_eq!(observed, expected);
    reader.shutdown().await?;
    let mut b = connect(endpoint).await?;
    let second = create(&mut b, agent).await?;
    assert_ne!(first.session, second.session);
    rejected(
        invoke(&mut b, &second, &contract, &id, Fixture::Empty).await?,
        StandardErrorCode::NotFound,
    )?;
    close(&mut b, second).await?;
    assert_eq!(
        invoke(&mut a, &first, &contract, &id, Fixture::Empty).await?,
        expected
    );
    close(&mut a, first).await
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires isolated daemon; invoked by tests/first_inference.py"]
async fn execution_status_over_real_daemon() -> Result<()> {
    let origin = env::var("NORTH_TEST_STATUS_ORIGIN")?;
    let bearer = env::var("NORTH_TEST_STATUS_BEARER")?;
    let endpoint = Endpoint::new(&origin, &bearer)?;
    tokio::time::timeout(Duration::from_secs(10), witness(&endpoint)).await?
}
