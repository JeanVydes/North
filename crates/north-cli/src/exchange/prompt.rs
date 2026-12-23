//! One submitted prompt and its streamed observation.

use std::{collections::VecDeque, num::NonZeroUsize};

use north_selection::BindingAlias;
use raep_client::{Carrier, MessageAssembler};
use raep_types::{
    Attachment, Content, ContentPart, Event, ExecutionId, ExecutionOutcome, Frame, InvocationId,
    Message, MessageId, Request, SubmitRequest,
};
use tokio::io::AsyncWrite;

use super::session::{admission, next, send};
use super::{Client, Error, MAX_EVENTS, MAX_OUTPUT_BYTES, Output, output};
use raep_client::Processed;

fn request<E: std::error::Error + 'static>(
    binding: &Attachment,
    text: String,
    selected: Option<&BindingAlias>,
) -> Result<SubmitRequest, Error<E>> {
    let mut parts = vec![ContentPart::Text(text)];
    if let Some(alias) = selected {
        let selection = north_selection::Selection {
            binding: alias.clone(),
        };
        parts.push(ContentPart::Extension(
            selection.extension_content().map_err(|_| Error::Protocol)?,
        ));
    }
    Ok(SubmitRequest {
        attachment: binding.attachment.clone(),
        invocation: InvocationId::generate(),
        message: Message {
            id: MessageId::generate(),
            content: Content::new(parts).map_err(|_| Error::Limit)?,
        },
    })
}

pub(super) async fn submit<C: Carrier>(
    client: &mut Client<C>,
    binding: &Attachment,
    text: String,
    selected: Option<BindingAlias>,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<C::Error>> {
    let assembler = MessageAssembler::new(
        binding,
        None,
        NonZeroUsize::MIN,
        NonZeroUsize::new(MAX_OUTPUT_BYTES).ok_or(Error::Limit)?,
    );
    let request = request::<C::Error>(binding, text, selected.as_ref())?;
    let submit = send(client, Request::Submit(request)).await?;
    let mut early = VecDeque::new();
    let execution = admission(client, &submit, &mut early).await?;
    consume(client, &execution, early, assembler, output).await
}

/// Admits one input and prints its execution receipt without consuming events.
pub(super) async fn submit_only<C: Carrier>(
    client: &mut Client<C>,
    binding: &Attachment,
    text: String,
    selected: Option<BindingAlias>,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<C::Error>> {
    let request = request::<C::Error>(binding, text, selected.as_ref())?;
    let submit = send(client, Request::Submit(request)).await?;
    let mut early = VecDeque::new();
    let execution = admission(client, &submit, &mut early).await?;
    // Confirm racing observations but do not consume their content.
    let line = serde_json::to_string(&raep_types::ExecutionAccepted { execution })
        .map_err(|_| Error::Protocol)?;
    output::json_line(&line, output).await
}

async fn consume<C: Carrier>(
    client: &mut Client<C>,
    execution: &ExecutionId,
    mut early: VecDeque<Processed>,
    mut assembler: MessageAssembler,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<C::Error>> {
    let mut message = Output::Absent;
    for _ in 0..MAX_EVENTS {
        let item = match early.pop_front() {
            Some(item) => item,
            None => next(client).await?,
        };
        let Frame::Event(frame) = &item.frame else {
            return Err(Error::Protocol);
        };
        if frame.message.execution() != Some(execution) {
            return Err(Error::Protocol);
        }
        if assembler.apply(&item)?.is_some() {
            message = Output::Applied;
        } else if matches!(frame.message, Event::Message(_)) {
            message = Output::Streaming;
        }
        if let Some(result) = output::present(&frame.message, output).await? {
            if !early.is_empty()
                || (matches!(result, ExecutionOutcome::Completed { .. })
                    && matches!(message, Output::Streaming))
            {
                return Err(Error::Protocol);
            }
            client.confirm_processed(&item)?;
            return output::status(result);
        }
        client.confirm_processed(&item)?;
    }
    Err(Error::Limit)
}
