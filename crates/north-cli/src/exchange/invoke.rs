//! Immediate session operations only. The carrier bounds frames; only the
//! official RAEP invocation fields own JSON, never the application domain.
use super::{Error, MAX_EVENTS, MAX_OUTPUT_BYTES, close, create, next, reply, send, timestamp};
use raep_client::{Carrier, Client};
use raep_types::{
    DiscoveryResult, Frame, FrameId, InvocationId, InvocationMode, InvocationOutcome,
    InvokeRequest, OperationContractId, Request, ResourceKind, ResourceRef, Response,
};
use tokio::io::{AsyncWrite, AsyncWriteExt};

pub(super) async fn call<C: Carrier>(
    client: &mut Client<C>,
    catalog: &DiscoveryResult,
    contract: OperationContractId,
    body: &str,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<C::Error>> {
    let mut matches = catalog.operations.iter().filter(|op| op.id == contract);
    let descriptor = matches.next().ok_or(Error::Operation)?;
    if matches.next().is_some()
        || descriptor.mode != InvocationMode::Immediate
        || !descriptor.resources.contains(&ResourceKind::Session)
    {
        return Err(Error::Operation);
    }
    let input = serde_json::from_str(body).map_err(|_| Error::Input)?;
    let binding = create(client, catalog).await?;
    let request = InvokeRequest {
        attachment: binding.attachment.clone(),
        invocation: InvocationId::generate(),
        contract,
        resource: ResourceRef::Session(binding.session.clone()),
        input,
    };
    let result = exchange(client, request, output).await;
    let cleanup = close(client, binding).await;
    result?;
    cleanup
}

async fn exchange<C: Carrier>(
    client: &mut Client<C>,
    request: InvokeRequest,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<C::Error>> {
    let id = send(client, Request::Invoke(request)).await?;
    let Response::Invoked(InvocationOutcome::Returned(value)) = answer(client, &id).await? else {
        return Err(Error::Protocol);
    };
    let mut line = serde_json::to_string(&value).map_err(|_| Error::Protocol)?;
    if line.len() >= MAX_OUTPUT_BYTES {
        return Err(Error::Limit);
    }
    if line.chars().any(char::is_control) {
        return Err(Error::ControlCharacter);
    }
    line.push('\n');
    output.write_all(line.as_bytes()).await?;
    output.flush().await?;
    Ok(())
}

// Only the correlated response is output. Deliberately consume unrelated
// observations on our own disposable stream, including those racing Close.
// The official client checks stream identity and contiguous processing.
pub(super) async fn answer<C: Carrier>(
    client: &mut Client<C>,
    id: &FrameId,
) -> Result<Response, Error<C::Error>> {
    for _ in 0..MAX_EVENTS {
        let item = next(client).await?;
        if !matches!(item.frame, Frame::Event(_)) {
            return reply(item, id);
        }
        client.confirm_processed(&item)?;
        client
            .acknowledge_confirmed(timestamp()?)
            .await?
            .ok_or(Error::Protocol)?;
    }
    Err(Error::Limit)
}
