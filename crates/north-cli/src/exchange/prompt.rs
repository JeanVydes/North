//! One submitted prompt and its streamed observation.

use std::{collections::VecDeque, num::NonZeroUsize};

use super::assembly::NorthMessageAssembler as MessageAssembler;
use north_domain::{
    Attachment, Event, ExecutionId, ExecutionOutcome, ExtensionPart, Frame, InvocationId, Message,
    NorthDomain, Part, Request, Role, SubmitRequest, TextPart,
};
use north_selection::BindingAlias;
use tokio::io::AsyncWrite;

use super::OwnedSession;
use super::session::{acknowledge, admission, next, send};
use super::{Client, Error, MAX_EVENTS, MAX_OUTPUT_BYTES, Output, output};
use raep_client::{Carrier, Processed};

fn request<E: std::error::Error + 'static>(
    binding: &Attachment,
    text: String,
    selected: Option<&BindingAlias>,
) -> Result<SubmitRequest, Error<E>> {
    let mut parts = vec![Part::Text(TextPart::new(text))];
    if let Some(alias) = selected {
        let selection = north_selection::Selection {
            binding: alias.clone(),
        };
        let content = selection.extension_content().map_err(|_| Error::Protocol)?;
        parts.push(Part::Extension(ExtensionPart {
            namespace: content.name.to_string(),
            data: content.payload,
        }));
    }
    Ok(SubmitRequest {
        attachment: binding.attachment.clone(),
        invocation: InvocationId::generate(),
        message: Message::new(Role::User, parts),
    })
}

pub(super) async fn submit<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
    binding: &Attachment,
    text: String,
    selected: Option<BindingAlias>,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<C::Error>> {
    let assembler = MessageAssembler::new(
        binding,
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
pub(super) async fn submit_only<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
    binding: &Attachment,
    text: String,
    selected: Option<BindingAlias>,
    owned: &mut Option<OwnedSession>,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<C::Error>> {
    let request = request::<C::Error>(binding, text, selected.as_ref())?;
    let submit = send(client, Request::Submit(request)).await?;
    let mut early = VecDeque::new();
    let execution = admission(client, &submit, &mut early).await?;
    // The execution outlives this command; a session created here must
    // not be closed underneath it. (Reattached sessions are never
    // closed by cleanup either way.)
    if let Some(session) = owned.as_mut() {
        session.keep();
    }
    // Confirm racing observations but do not consume their content.
    let line = serde_json::to_string(&north_domain::ExecutionAccepted { execution })
        .map_err(|_| Error::Protocol)?;
    output::json_line(&line, output).await
}

async fn consume<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
    execution: &ExecutionId,
    mut early: VecDeque<Processed<NorthDomain>>,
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
            // A shared session may carry other executions' events.
            // They are not this prompt's output: acknowledge them so
            // the stream advances, but neither print nor fold them
            // into this prompt (use `events` to observe them).
            client.confirm_processed(&item)?;
            acknowledge(client).await?;
            continue;
        }
        // The assembler is the validity oracle for this execution's
        // stream (fold + lifecycle); text reaches stdout incrementally
        // through `present`, so the assembled message is deliberately
        // not reprinted. Its value is validation, not a second output.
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
