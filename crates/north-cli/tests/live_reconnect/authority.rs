//! A second connection with the same credential does not inherit control.

use super::{TestResult, attach, connect, request};
use raep_client::Client;
use raep_net::{Endpoint, NetworkCarrier};
use raep_types::{
    AttachAccess, AttachMode, AttachRequest, Attachment, Content, ContentPart, ErrorCode, Frame,
    InvocationId, Message, MessageId, Request, Response, SessionTarget, StandardErrorCode,
    SubmitRequest,
};

pub(super) async fn replace(
    endpoint: &Endpoint,
    mut previous: Client<NetworkCarrier>,
    original: Attachment,
) -> TestResult<(Client<NetworkCarrier>, Attachment)> {
    let mut current = connect(endpoint).await?;
    assert_ne!(
        current.handshake().welcome.connection,
        previous.handshake().welcome.connection
    );
    let replacement = attach(
        &mut current,
        AttachRequest {
            target: SessionTarget::Existing(original.session.clone()),
            access: AttachAccess::ReplaceController {
                expected: original.attachment.clone(),
            },
            invocation: InvocationId::generate(),
            after: None,
        },
    )
    .await?;
    assert_eq!(replacement.mode, AttachMode::Controller);
    assert_eq!(replacement.session, original.session);
    assert_eq!(replacement.stream, original.stream);
    assert_ne!(replacement.attachment, original.attachment);

    // The old connection is still live. Wait for a correlated refusal before
    // sending the sole accepted submission from the new controller.
    expect_forbidden(&mut previous, original).await?;
    previous.shutdown().await?;
    Ok((current, replacement))
}

async fn expect_forbidden(
    client: &mut Client<NetworkCarrier>,
    original: Attachment,
) -> TestResult<()> {
    let id = client
        .send(request(Request::Submit(SubmitRequest {
            attachment: original.attachment,
            invocation: InvocationId::generate(),
            message: Message {
                id: MessageId::generate(),
                content: Content::new(vec![ContentPart::Text("displaced controller".into())])?,
            },
        })))
        .await?;
    let reply = client
        .receive()
        .await?
        .ok_or("no displaced controller reply")?;
    let Frame::Response(response) = reply.frame else {
        return Err("expected a rejection before any execution events".into());
    };
    assert_eq!(response.header.metadata.request, id);
    let Response::Rejected(error) = response.message else {
        return Err("displaced controller retained submission authority".into());
    };
    assert_eq!(
        error.code,
        ErrorCode::Standard(StandardErrorCode::Forbidden)
    );
    Ok(())
}
