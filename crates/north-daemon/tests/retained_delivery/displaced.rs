//! Displaced controller rejection checks for retained mutating invocations.
use super::{
    AttachAccess, AttachRequest, Check, Client, ClientId, DiscoverRequest, Domain, Endpoint,
    Envelope, ErrorCode, Frame, FrameId, InvocationId, InvocationOutcome, Negotiate, NorthDomain,
    Request, Response, SessionTarget, StandardErrorCode, attach, exchange, request,
    run_retained_test,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::Notify;

async fn expect_rejected(
    client: &mut Client<NorthDomain, raep_net::NetworkCarrier<NorthDomain>>,
    expected_request: &FrameId,
) -> Check<north_domain::ProtocolError> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let msg = client
                .receive()
                .await?
                .ok_or("connection closed before correlated rejection")?;
            if let Frame::Response(response) = msg.frame {
                assert_eq!(response.header.metadata.request, *expected_request);
                return match response.message {
                    Response::Rejected(error) => Ok(error),
                    other => Err(format!("expected rejection, got {other:?}").into()),
                };
            }
        }
    })
    .await?
}

async fn exercise_displaced_controller(
    endpoint: Endpoint,
    _allowed: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
    started: Arc<Notify>,
    release: Arc<Notify>,
) -> Check {
    let offer = || -> Check<Negotiate> {
        Ok(Negotiate {
            client: ClientId::generate(),
            domain: NorthDomain::identity()?,
            capabilities: vec![],
        })
    };
    let mut first =
        Client::connect(endpoint.websocket::<NorthDomain>().await?, offer()?, 16).await?;
    let Response::Discovery(catalog) =
        exchange(&mut first, Request::Discover(DiscoverRequest {})).await?
    else {
        return Err("missing discovery".into());
    };
    let [operation] = catalog.operations.as_slice() else {
        return Err("missing operation".into());
    };
    let binding = attach(&mut first).await?;
    let invocation = InvocationId::generate();
    let req_frame_id = first
        .send(Envelope::new(
            FrameId::generate(),
            0,
            (),
            request(&binding, &operation.id, &invocation)?,
        ))
        .await?;
    started.notified().await;

    // Controller B atomically displaces Controller A while the retained work is in flight.
    let mut second =
        Client::connect(endpoint.websocket::<NorthDomain>().await?, offer()?, 16).await?;
    let replace = AttachRequest {
        target: SessionTarget::Existing(binding.session.clone()),
        access: AttachAccess::ReplaceController {
            expected: binding.attachment.clone(),
        },
        invocation: InvocationId::generate(),
        after: None,
    };
    let Response::Attached(replacement) = exchange(&mut second, Request::Attach(replace)).await?
    else {
        return Err("controller replacement denied".into());
    };

    release.notify_one();

    // Displaced Controller A must receive a correlated rejection, never the retained payload.
    let in_flight_error = expect_rejected(&mut first, &req_frame_id).await?;
    assert_eq!(
        in_flight_error.code,
        ErrorCode::Standard(StandardErrorCode::Forbidden),
        "unexpected rejection code for in-flight call: {in_flight_error:?}"
    );

    // Displaced Controller A cannot subsequently read the retained result either.
    let retry_frame_id = first
        .send(Envelope::new(
            FrameId::generate(),
            0,
            (),
            request(&binding, &operation.id, &invocation)?,
        ))
        .await?;
    let retry_error = expect_rejected(&mut first, &retry_frame_id).await?;
    assert_eq!(
        retry_error.code,
        ErrorCode::Standard(StandardErrorCode::Forbidden),
        "unexpected rejection code for retained read: {retry_error:?}"
    );

    // Replacement Controller B reads the exact retained result without re-executing.
    let reply = exchange(
        &mut second,
        request(&replacement, &operation.id, &invocation)?,
    )
    .await?;
    assert!(
        matches!(reply, Response::Invoked(InvocationOutcome::Returned(ref value)) if value == "original"),
        "expected retained result for replacement controller, got {reply:?}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let _ = first.shutdown().await;
    second.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn displaced_controller_cannot_receive_or_read_retained_result() -> Check {
    run_retained_test(
        north_operation_api::SideEffect::Mutating,
        exercise_displaced_controller,
    )
    .await
}
