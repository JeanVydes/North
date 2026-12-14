//! Public port challenge integration. No Host permits or provider execution.
use super::{DurableSessionJournal, FixturePort, Journal};
use north_runtime::{Owner, PrincipalId, ScopeId};
use raep_core::{Fingerprint, OperationKey};
use raep_ports::{
    DurableAdmission, InteractionDenial, JournalEntry, ObservationCursor, OperationIntent,
    OperationReservation,
};
use raep_types::{
    ApprovalDecision, CapabilitySet, Content, ContentPart, Envelope, ErrorCode, Event,
    EventPosition, ExecutionAccepted, ExecutionId, FrameId, InteractionAnswer, InteractionEvent,
    InteractionId, InteractionOpened, InteractionRequest, InvocationId, Message, MessageId,
    Observed, Principal, ProtocolError, ResourceRef, Response, Sequence, SessionId,
    StandardErrorCode, StreamId, StreamPosition, SubjectId,
};

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn open(path: &std::path::Path) -> Check<FixturePort> {
    let owner = Owner::new(
        PrincipalId::new("alice")?,
        ScopeId::new("challenge-fixture")?,
    );
    Ok(FixturePort::new(Journal::open(path, owner)?))
}

fn reserve(session: &SessionId, intent: OperationIntent) -> Check<OperationReservation> {
    let principal = Principal {
        subject: SubjectId::new("alice")?,
        tenant: None,
    };
    Ok(OperationReservation {
        allow_effect: true,
        session: session.clone(),
        key: OperationKey::new(
            principal,
            ResourceRef::Session(session.clone()),
            InvocationId::generate(),
        ),
        fingerprint: Fingerprint::new([7; 32]),
        intent,
        now_millis: 10,
        retention_millis: 120,
        retry_with_stable_key: false,
    })
}

fn entry(
    session: &SessionId,
    stream: &StreamId,
    sequence: Sequence,
    execution: &ExecutionId,
    event: InteractionEvent,
) -> Check<JournalEntry> {
    let position = StreamPosition {
        stream: stream.clone(),
        sequence,
    };
    Ok(JournalEntry {
        envelope: Envelope::new(
            FrameId::generate(),
            10,
            EventPosition {
                session: session.clone(),
                position,
                request: None,
            },
            Event::Interaction(Observed {
                execution: execution.clone(),
                value: event,
            }),
        ),
        operation: None,
        cursor: Some(ObservationCursor::new(format!("host:{}", sequence.get()))?),
    })
}

async fn create_pending(port: &FixturePort, id: &SessionId, token: u64) -> Check<ExecutionId> {
    let input = Message {
        id: MessageId::generate(),
        content: Content::new(vec![ContentPart::Text("fixture".into())])?,
    };
    let request = reserve(
        id,
        OperationIntent::Submission {
            input: Box::new(input),
            negotiated: CapabilitySet::new(),
        },
    )?;
    assert_eq!(
        port.reserve_operation(&request, token).await?,
        DurableAdmission::Reserved
    );
    let execution = ExecutionId::generate();
    let response = Response::Accepted(ExecutionAccepted {
        execution: execution.clone(),
    });
    port.settle_operation(id, &request.key, &request.fingerprint, &response, 10, token)
        .await?;
    Ok(execution)
}

#[tokio::test]
async fn unknown_response_claim_survives_reopen_and_cannot_be_reclaimed() -> Check {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("fixture");
    let port = open(&path)?;
    let id = SessionId::generate();
    let lease = port.acquire(id.as_str(), "daemon", 120_000).await?;
    let token = lease.fencing_token;
    let stream = port.recover(id.as_str(), 8, 65_536, 8, token).await?.stream;
    let execution = create_pending(&port, &id, token).await?;
    let challenge = InteractionId::generate();
    let opened = InteractionEvent::Opened(InteractionOpened {
        id: challenge.clone(),
        expires_at_ms: 20,
        request: InteractionRequest::Approval("fixture".into()),
    });
    port.append(
        entry(&id, &stream, Sequence::MIN, &execution, opened)?,
        token,
    )
    .await?;

    let intent = OperationIntent::RespondInteraction {
        interaction: challenge.clone(),
        answer: Box::new(InteractionAnswer::Approval(ApprovalDecision::Deny)),
    };
    let mut answer = reserve(&id, intent.clone())?;
    let mut competitor = reserve(&id, intent)?;
    competitor.allow_effect = false;
    assert_eq!(
        port.reserve_operation(&competitor, token).await?,
        DurableAdmission::EffectLimit
    );
    competitor.allow_effect = true;
    assert_eq!(
        port.reserve_operation(&answer, token).await?,
        DurableAdmission::Reserved
    );
    let unknown = Response::Rejected(ProtocolError::new(
        ErrorCode::Standard(StandardErrorCode::Indeterminate),
        "test-only uncertain result",
    ));
    assert!(
        port.settle_operation(&id, &answer.key, &answer.fingerprint, &unknown, 11, token)
            .await
            .is_err()
    );
    assert_eq!(
        port.reserve_operation(&competitor, token).await?,
        DurableAdmission::InteractionDenied(InteractionDenial::Conflict)
    );
    port.mark_operation_indeterminate(&id, &answer.key, &answer.fingerprint, token)
        .await?;
    drop(port);

    let port = open(&path)?;
    assert_eq!(
        port.recover(id.as_str(), 8, 65_536, 8, token).await?.stream,
        stream
    );
    answer.retry_with_stable_key = true;
    assert_eq!(
        port.reserve_operation(&answer, token).await?,
        DurableAdmission::Indeterminate
    );
    assert_eq!(
        port.reserve_operation(&competitor, token).await?,
        DurableAdmission::InteractionDenied(InteractionDenial::Conflict)
    );
    let response = Response::InteractionReceived(challenge.clone());
    port.settle_operation(&id, &answer.key, &answer.fingerprint, &response, 11, token)
        .await?;
    assert_eq!(
        port.reserve_operation(&answer, token).await?,
        DurableAdmission::Replayed {
            outcome: Box::new(response)
        }
    );
    let resolved = InteractionEvent::Resolved(challenge);
    let next = Sequence::new(2).ok_or("invalid sequence")?;
    port.append(entry(&id, &stream, next, &execution, resolved)?, token)
        .await?;
    assert_eq!(
        port.reserve_operation(&competitor, token).await?,
        DurableAdmission::InteractionDenied(InteractionDenial::NotFound)
    );
    Ok(())
}
