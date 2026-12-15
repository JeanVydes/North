//! A second connection with the same credential does not inherit control.

use super::{TestResult, attach, connect, request};
use raep_client::Client;
use raep_net::{Endpoint, NetworkCarrier};
use raep_types::{
    ApprovalDecision, AttachAccess, AttachMode, AttachRequest, Attachment, AttachmentId, Content,
    ContentPart, ErrorCode, Frame, InteractionAnswer, InteractionId, InteractionResponse,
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
    reject_unsolicited_approval(
        &mut previous,
        &original.attachment,
        &mut current,
        &replacement.attachment,
    )
    .await?;
    let submit = Request::Submit(SubmitRequest {
        attachment: original.attachment,
        invocation: InvocationId::generate(),
        message: Message {
            id: MessageId::generate(),
            content: Content::new(vec![ContentPart::Text("displaced controller".into())])?,
        },
    });
    reject(&mut previous, submit, StandardErrorCode::Forbidden).await?;
    previous.shutdown().await?;
    Ok((current, replacement))
}

async fn reject_unsolicited_approval(
    previous: &mut Client<NetworkCarrier>,
    original: &AttachmentId,
    current: &mut Client<NetworkCarrier>,
    replacement: &AttachmentId,
) -> TestResult<()> {
    // No challenge was opened. A displaced controller must fail the authority
    // check before lookup; the current one still needs a pending interaction.
    let interaction = InteractionId::generate();
    let approval = |attachment: &AttachmentId| {
        Request::RespondInteraction(InteractionResponse {
            attachment: attachment.clone(),
            invocation: InvocationId::generate(),
            interaction: interaction.clone(),
            answer: InteractionAnswer::Approval(ApprovalDecision::Approve),
        })
    };
    reject(previous, approval(original), StandardErrorCode::Forbidden).await?;
    reject(current, approval(replacement), StandardErrorCode::NotFound).await
}

async fn reject(
    client: &mut Client<NetworkCarrier>,
    action: Request,
    expected: StandardErrorCode,
) -> TestResult<()> {
    let id = client.send(request(action)).await?;
    let reply = client.receive().await?.ok_or("missing authority reply")?;
    let Frame::Response(response) = reply.frame else {
        return Err("expected a rejection before any execution events".into());
    };
    assert_eq!(response.header.metadata.request, id);
    let Response::Rejected(error) = response.message else {
        return Err("expected a rejected request".into());
    };
    assert_eq!(error.code, ErrorCode::Standard(expected));
    Ok(())
}
