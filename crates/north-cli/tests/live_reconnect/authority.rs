//! A second connection with the same credential does not inherit control.

use super::{TestResult, attach, connect, request};
use north_domain::NorthDomain;
use north_domain::{
    AttachAccess, AttachMode, AttachRequest, Attachment, AttachmentId, ErrorCode, Frame,
    InteractionId, InteractionResponse, InvocationId, Message, NorthInteractionAnswer, Request,
    Response, SessionTarget, StandardErrorCode, SubmitRequest,
};
use raep_client::Client;
use raep_net::{Endpoint, NetworkCarrier};

pub(super) async fn replace(
    endpoint: &Endpoint,
    mut previous: Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    original: Attachment,
) -> TestResult<(Client<NorthDomain, NetworkCarrier<NorthDomain>>, Attachment)> {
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
        message: Message::user("displaced controller"),
    });
    reject(&mut previous, submit, StandardErrorCode::Forbidden).await?;
    previous.shutdown().await?;
    Ok((current, replacement))
}

async fn reject_unsolicited_approval(
    previous: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    original: &AttachmentId,
    current: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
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
            answer: NorthInteractionAnswer::Approval(true),
        })
    };
    reject(previous, approval(original), StandardErrorCode::Forbidden).await?;
    reject(current, approval(replacement), StandardErrorCode::NotFound).await
}

async fn reject(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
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
