//! Reconnection and unresolved-request recovery contract tests for `NorthClient`.

#[allow(dead_code, reason = "shared mock carrier helpers used across tests")]
#[path = "mock/carrier.rs"]
mod mock;

use mock::{
    Check, MockCarrier, MockTransport, MockTransportError, SharedSent, new_attachment, reply_frame,
};
use north_client::{
    ClientConfig, ClientCoreError, ClientTransport, FixedClock, NorthClient, SubmissionRequest,
};
use north_domain::{AttachAccess, Frame, Message, NorthSessionTarget, Request, Response};
use raep_client::{ConnectError, ReconnectError};

fn assert_send<T: Send>(_: &T) {}

#[test]
fn connect_and_reconnect_with_transport_port_and_dyn_object_safety() -> Check {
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
    let c2 = MockCarrier::new(sent).with_handshake()?.with_responder({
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
    let transport: Box<dyn ClientTransport<Carrier = MockCarrier>> =
        Box::new(MockTransport::from_results(vec![
            Err(MockTransportError("initial open failed")),
            Ok(c1),
            Err(MockTransportError("reconnect open failed")),
            Ok(c2),
        ]));
    mock::block_on(async {
        let connect_fut =
            NorthClient::connect_with(&transport, ClientConfig::default(), FixedClock::new(10));
        assert_send(&connect_fut);
        let err = connect_fut.await.err().ok_or("expected open failure")?;
        assert!(matches!(
            err,
            ClientCoreError::Connect(ConnectError::Carrier(MockTransportError(
                "initial open failed"
            )))
        ));
        let mut client =
            NorthClient::connect_with(&transport, ClientConfig::default(), FixedClock::new(10))
                .await?;
        let attached = client.create_session(NorthSessionTarget::Service).await?;
        let reconnect_fail = client
            .reconnect_with(&transport, attached.session.clone(), AttachAccess::Observe)
            .await
            .err()
            .ok_or("expected reconnect open failure")?;
        assert!(matches!(
            reconnect_fail,
            ClientCoreError::Reconnect(ReconnectError::Connect(ConnectError::Carrier(
                MockTransportError("reconnect open failed")
            )))
        ));
        let resumed = client
            .reconnect_with(&transport, attached.session, AttachAccess::Observe)
            .await?;
        assert_eq!(resumed.session, binding.session);
        client.shutdown().await?;
        Ok(())
    })
}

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
