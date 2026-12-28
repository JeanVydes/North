//! Reconnection and unresolved-request recovery contract tests for `NorthClient`.

#[allow(dead_code, reason = "shared mock carrier helpers used across tests")]
#[path = "mock/carrier.rs"]
mod mock;

use mock::{Check, MockCarrier, SharedSent, new_attachment, reply_frame};
use north_client::{ClientConfig, ClientCoreError, FixedClock, NorthClient, SubmissionRequest};
use north_domain::{AttachAccess, Frame, Message, NorthSessionTarget, Request, Response};

#[test]
fn reconnect_preserves_unresolved_requests_without_resubmitting() -> Check {
    let binding = new_attachment();
    let sent = SharedSent::default();
    let c1 = MockCarrier::new(sent.clone())
        .with_handshake()?
        .with_responder({
            let binding = binding.clone();
            move |req| match &req.message {
                Request::Attach(_) => vec![reply_frame(
                    &req.header.id,
                    Response::Attached(binding.clone()),
                )],
                _ => vec![],
            }
        });
    let c2 = MockCarrier::new(sent.clone())
        .with_handshake()?
        .with_responder({
            let mut binding = binding.clone();
            binding.mode = north_domain::AttachMode::Observer;
            move |req| match &req.message {
                Request::Attach(_) => vec![reply_frame(
                    &req.header.id,
                    Response::Attached(binding.clone()),
                )],
                _ => vec![],
            }
        });
    mock::block_on(async {
        let mut client =
            NorthClient::connect(c1, ClientConfig::default(), FixedClock::new(10)).await?;
        let attached = client.create_session(NorthSessionTarget::Service).await?;
        let err = client
            .submit(SubmissionRequest::new(Message::user("drop-reply")))
            .await
            .err()
            .ok_or("expected end of stream")?;
        assert!(matches!(err, ClientCoreError::EndOfStream));
        let resumed = client
            .reconnect(c2, attached.session, AttachAccess::Observe)
            .await?;
        assert_eq!(resumed.session, binding.session);
        let unresolved = client.take_unresolved_requests();
        assert_eq!(unresolved.len(), 1);
        assert!(matches!(
            unresolved.first().map(north_client::Unanswered::request),
            Some(Request::Submit(_))
        ));
        let sent_after: Vec<_> = sent
            .drain()
            .into_iter()
            .filter(|f| matches!(f, Frame::Request(r) if matches!(r.message, Request::Submit(_))))
            .collect();
        assert_eq!(sent_after.len(), 1);
        Ok(())
    })
}
