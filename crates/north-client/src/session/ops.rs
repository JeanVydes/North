//! Operation invocation, cancellation, interaction, steering, and streaming input.

use super::NorthClient;
use crate::clock::ClientClock;
use crate::errors::ClientCoreError;
use crate::requests::{RawInvocation, SubmissionRequest, TypedInvocation};
use north_domain::{
    CancelRequest, Content, ExecutionId, InputChunk, InteractionId, InteractionResponse,
    InvocationId, InvocationOutcome, InvokeRequest, NorthDomain, NorthInteractionAnswer,
    NorthMessageId, OperationContractId, Request, ResourceRef, Response, SteerRequest,
    StreamInputRequest,
};
use raep_client::Carrier;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

#[derive(Serialize)]
struct WireInvoke<'a, I> {
    attachment: &'a north_domain::AttachmentId,
    invocation: &'a InvocationId,
    contract: &'a OperationContractId,
    resource: &'a ResourceRef,
    input: &'a I,
}

#[derive(Serialize)]
struct WireInvokePrefix<'a> {
    attachment: &'a north_domain::AttachmentId,
    invocation: &'a InvocationId,
    contract: &'a OperationContractId,
    resource: &'a ResourceRef,
}

#[derive(Deserialize)]
#[serde(tag = "type", content = "payload")]
enum WireInvoked<O> {
    #[serde(rename = "response.invoked")]
    Invoked(InvocationOutcome<O>),
}

impl<C: Carrier<NorthDomain>, K: ClientClock> NorthClient<C, K> {
    /// Submits one message on the active session and returns its execution identifier.
    ///
    /// # Errors
    /// Returns [`ClientCoreError::NotAttached`], binding, transport, rejection, or protocol errors.
    pub async fn submit(
        &mut self,
        request: SubmissionRequest,
    ) -> Result<ExecutionId, ClientCoreError<C::Error>> {
        let attachment = self.require_attachment()?.attachment.clone();
        let (invocation, message) = request.into_wire()?;
        let id = self
            .send_req(Request::Submit(north_domain::SubmitRequest {
                attachment,
                invocation,
                message,
            }))
            .await?;
        let Response::Accepted(accepted) = self.wait_reply(&id).await? else {
            return Err(ClientCoreError::Protocol("expected accepted response"));
        };
        Ok(accepted.execution)
    }

    /// Invokes a discovered operation with strongly typed input and output payloads.
    ///
    /// # Errors
    /// Returns [`ClientCoreError::NotAttached`], codec, transport, rejection, or protocol errors.
    pub async fn invoke_typed<I: Serialize, O: DeserializeOwned>(
        &mut self,
        request: TypedInvocation<I>,
    ) -> Result<InvocationOutcome<O>, ClientCoreError<C::Error>> {
        let attachment = self.require_attachment()?.attachment.clone();
        let wire = WireInvoke {
            attachment: &attachment,
            invocation: &request.invocation,
            contract: &request.contract,
            resource: &request.resource,
            input: &request.input,
        };
        let bytes = serde_json::to_vec(&wire)
            .map_err(|_| ClientCoreError::Codec("failed to encode typed invocation input"))?;
        let invoke: InvokeRequest = serde_json::from_slice(&bytes)
            .map_err(|_| ClientCoreError::Codec("encoded invocation violated wire contract"))?;
        let id = self.send_req(Request::Invoke(invoke)).await?;
        let response = self.wait_reply(&id).await?;
        if !matches!(response, Response::Invoked(_)) {
            return Err(ClientCoreError::Protocol("expected invoked response"));
        }
        let encoded = serde_json::to_vec(&response)
            .map_err(|_| ClientCoreError::Codec("failed to encode invoked response"))?;
        let WireInvoked::Invoked(outcome) = serde_json::from_slice(&encoded)
            .map_err(|_| ClientCoreError::Codec("failed to decode typed operation output"))?;
        Ok(outcome)
    }

    /// Invokes a discovered operation from a bounded raw JSON string and returns
    /// any returned payload as a JSON string.
    ///
    /// # Errors
    /// Returns [`ClientCoreError::NotAttached`], codec, transport, rejection, or protocol errors.
    pub async fn invoke_raw(
        &mut self,
        request: RawInvocation,
    ) -> Result<InvocationOutcome<String>, ClientCoreError<C::Error>> {
        let attachment = self.require_attachment()?.attachment.clone();
        let prefix = serde_json::to_string(&WireInvokePrefix {
            attachment: &attachment,
            invocation: &request.invocation,
            contract: &request.contract,
            resource: &request.resource,
        })
        .map_err(|_| ClientCoreError::Codec("failed to encode invocation envelope"))?;
        let trimmed = prefix
            .strip_suffix('}')
            .ok_or(ClientCoreError::Codec("malformed invocation envelope"))?;
        let mut raw_wire = String::with_capacity(
            trimmed
                .len()
                .saturating_add(request.input_json.len())
                .saturating_add(16),
        );
        raw_wire.push_str(trimmed);
        raw_wire.push_str(",\"input\":");
        raw_wire.push_str(&request.input_json);
        raw_wire.push('}');
        let invoke: InvokeRequest = serde_json::from_str(&raw_wire)
            .map_err(|_| ClientCoreError::Codec("invalid raw JSON operation input"))?;
        let id = self.send_req(Request::Invoke(invoke)).await?;
        match self.wait_reply(&id).await? {
            Response::Invoked(InvocationOutcome::Returned(value)) => serde_json::to_string(&value)
                .map(InvocationOutcome::Returned)
                .map_err(|_| ClientCoreError::Codec("failed to serialize returned output")),
            Response::Invoked(InvocationOutcome::Started(execution)) => {
                Ok(InvocationOutcome::Started(execution))
            }
            _ => Err(ClientCoreError::Protocol("expected invoked response")),
        }
    }

    /// Requests cancellation of an execution (acknowledges request, not settlement).
    ///
    /// # Errors
    /// Returns [`ClientCoreError::NotAttached`], transport, rejection, or protocol errors.
    pub async fn cancel(
        &mut self,
        execution: ExecutionId,
    ) -> Result<ExecutionId, ClientCoreError<C::Error>> {
        let attachment = self.require_attachment()?.attachment.clone();
        let id = self
            .send_req(Request::Cancel(CancelRequest {
                attachment,
                invocation: InvocationId::generate(),
                execution,
            }))
            .await?;
        let Response::CancellationRequested(target) = self.wait_reply(&id).await? else {
            return Err(ClientCoreError::Protocol(
                "expected cancellation_requested response",
            ));
        };
        Ok(target)
    }

    /// Answers an open interaction challenge at most once.
    ///
    /// # Errors
    /// Returns [`ClientCoreError::NotAttached`], transport, rejection, or protocol errors.
    pub async fn respond_interaction(
        &mut self,
        interaction: InteractionId,
        answer: NorthInteractionAnswer,
    ) -> Result<InteractionId, ClientCoreError<C::Error>> {
        let attachment = self.require_attachment()?.attachment.clone();
        let id = self
            .send_req(Request::RespondInteraction(InteractionResponse {
                attachment,
                invocation: InvocationId::generate(),
                interaction,
                answer,
            }))
            .await?;
        let Response::InteractionReceived(received) = self.wait_reply(&id).await? else {
            return Err(ClientCoreError::Protocol(
                "expected interaction_received response",
            ));
        };
        Ok(received)
    }

    /// Sends steering content toward an active execution.
    ///
    /// # Errors
    /// Returns [`ClientCoreError::NotAttached`], transport, rejection, or protocol errors.
    pub async fn steer(
        &mut self,
        execution: ExecutionId,
        content: Content,
    ) -> Result<(), ClientCoreError<C::Error>> {
        let attachment = self.require_attachment()?.attachment.clone();
        let id = self
            .send_req(Request::Steer(SteerRequest {
                attachment,
                invocation: InvocationId::generate(),
                execution,
                content,
            }))
            .await?;
        match self.wait_reply(&id).await? {
            Response::Steered(_) => Ok(()),
            _ => Err(ClientCoreError::Protocol("expected steered response")),
        }
    }

    /// Sends one incremental input chunk for a streaming message.
    ///
    /// # Errors
    /// Returns [`ClientCoreError::NotAttached`], transport, rejection, or protocol errors.
    pub async fn stream_input(
        &mut self,
        message: NorthMessageId,
        index: u32,
        chunk: InputChunk,
    ) -> Result<NorthMessageId, ClientCoreError<C::Error>> {
        let attachment = self.require_attachment()?.attachment.clone();
        let id = self
            .send_req(Request::StreamInput(StreamInputRequest {
                attachment,
                invocation: InvocationId::generate(),
                message,
                index,
                chunk,
            }))
            .await?;
        let Response::InputReceived(received) = self.wait_reply(&id).await? else {
            return Err(ClientCoreError::Protocol(
                "expected input_received response",
            ));
        };
        Ok(received)
    }
}
