//! The concrete North application vocabulary used with generic RAEP 3.0.
#![warn(missing_docs)]

mod artifact;
mod encoding;
mod exposure;
mod identity;
mod interaction;
mod message;

pub use raep_types::{
    AdvertisedCapability, AttachAccess, AttachMode, Attachment, AttachmentId, BoundedBytes,
    CancelRequest, CapabilitySet, ClientId, CloseRequest, ConnectionId, ContractVersion, Control,
    Correlation, DeliveryInterrupted, DetachRequest, DiscoverRequest, Domain, DomainIdentity,
    Envelope, ErrorCode, EventPosition, ExecutionAccepted, ExecutionId, ExecutionLifecycle,
    ExecutionObservation as DomainExecutionObservation, ExecutionOutcome, ExtensionName,
    ExtensionResourceRef, FrameId, Hello, HelloLimits, Idempotency, InteractionChallenge,
    InteractionId, InvocationId, InvocationMode, InvocationOutcome, Negotiate, Observed,
    OperationContractId, OperationReference, PresentationBudget, PresentationError,
    PresentationLimits, PresentationVocabulary, ProtocolError, ReplayGap, ResourceId, Scope,
    Sequence, SessionId, SideEffect, StandardCapability, StandardErrorCode, StandardScope,
    StreamId, StreamPosition, TransferChunk, Welcome,
};
use serde::{Deserialize, Serialize};

pub use artifact::{
    ARTIFACT_EXTENSION_NAME, ArtifactId, ArtifactIdError, BLOB_RESOURCE_PREFIX,
    RELEASE_RESOURCE_PREFIX, TRANSFER_RESOURCE_PREFIX, artifact_resource_ref,
    is_release_resource_id, is_transfer_resource_id, parse_release_resource_id,
    session_release_tag,
};
pub use encoding::{EncodingError, encoded_len, encoded_len_limited};
pub use exposure::{expose_message, expose_part, reasoning_exposed};
pub use identity::{
    AgentWorkspaceScope, NorthAgent, NorthAgentId, NorthIdentifierError, NorthMessageId,
    NorthResource, NorthResourceKind, NorthSessionTarget,
};
pub use interaction::{NorthInteractionAnswer, NorthInteractionRequest};
pub use message::{NorthActivity, NorthMessageEvent};

pub use norte_core::{
    CallId, ExtensionPart, FinishReason, Message, Part, ReasoningPart, ReasoningVisibility, Role,
    StreamAccumulator, StreamEvent, StreamLimits, TextPart, ToolCallPart, ToolName, ToolResultPart,
    Usage,
};

/// Agent identity alias for migrated North consumers.
pub type AgentId = NorthAgentId;
/// Message identity alias for migrated North consumers.
pub type MessageId = NorthMessageId;
/// North message event alias.
pub type MessageEvent = NorthMessageEvent;
/// North domain content type.
pub type Content = Vec<norte_core::Part>;
/// North domain content-part type.
pub type ContentPart = norte_core::Part;

/// Explicit absence of Presentation support in North.
///
/// This type is uninhabited: North neither defines a presentation vocabulary
/// nor announces/negotiates the RAEP `presentation` capability.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub enum UnsupportedPresentation {}

impl PresentationVocabulary for UnsupportedPresentation {
    type Resource = NorthResource;

    fn validate(
        &self,
        _limits: &PresentationLimits,
        _budget: &mut PresentationBudget,
    ) -> Result<(), PresentationError> {
        match *self {}
    }

    fn operations(
        &self,
        _default_resource: &raep_types::ResourceRef<Self::Resource>,
    ) -> Vec<OperationReference<Self::Resource>> {
        match *self {}
    }
}

/// RAEP frame specialized to `NorthDomain`.
pub type Frame = raep_types::Frame<NorthDomain>;
/// RAEP request specialized to `NorthDomain`.
pub type Request = raep_types::Request<NorthDomain>;
/// RAEP response specialized to `NorthDomain`.
pub type Response = raep_types::Response<NorthDomain>;
/// RAEP event specialized to `NorthDomain`.
pub type Event = raep_types::Event<NorthDomain>;
/// Resource reference specialized to `NorthDomain`.
pub type ResourceRef = raep_types::ResourceRef<NorthResource>;
/// Resource kind specialized to `NorthDomain`.
pub type ResourceKind = raep_types::ResourceKind<NorthResourceKind>;
/// Session creation target specialized to `NorthDomain`.
pub type SessionTarget = raep_types::SessionTarget<NorthSessionTarget>;
/// Public agent descriptor specialized to `NorthDomain`.
pub type AgentDescriptor = raep_types::AgentDescriptor<NorthAgent, ResourceRef>;
/// Discovery result specialized to `NorthDomain`.
pub type DiscoveryResult = raep_types::DiscoveryResult<NorthDomain>;
/// Operation descriptor specialized to `NorthDomain`.
pub type OperationDescriptor = raep_types::OperationDescriptor<NorthResourceKind>;
/// Attach request specialized to `NorthDomain`.
pub type AttachRequest = raep_types::AttachRequest<NorthDomain>;
/// Resource request specialized to `NorthDomain`.
pub type ResourceRequest = raep_types::ResourceRequest<NorthDomain>;
/// Resource result specialized to `NorthDomain`.
pub type ResourceResult = raep_types::ResourceResult<NorthDomain>;
/// Submit request specialized to `NorthDomain`.
pub type SubmitRequest = raep_types::SubmitRequest<NorthDomain>;
/// Invoke request specialized to `NorthDomain`.
pub type InvokeRequest = raep_types::InvokeRequest<NorthDomain>;
/// Interaction response request specialized to `NorthDomain`.
pub type InteractionResponse = raep_types::InteractionResponse<NorthInteractionAnswer>;
/// Steer request specialized to `NorthDomain`.
pub type SteerRequest = raep_types::SteerRequest<NorthDomain>;
/// Stream input request specialized to `NorthDomain`.
pub type StreamInputRequest = raep_types::StreamInputRequest<NorthDomain>;
/// Transfer request specialized to `NorthDomain`.
pub type TransferRequest = raep_types::TransferRequest<NorthDomain>;
/// Incremental input chunk specialized to `NorthDomain`.
pub type InputChunk = raep_types::InputChunk<norte_core::Part>;
/// Extension event specialized to `NorthDomain`.
pub type ExtensionEvent = raep_types::ExtensionEvent<NorthResource>;
/// Tool observation specialized to `NorthDomain`.
pub type ToolObservation = raep_types::ToolObservation<
    norte_core::CallId,
    norte_core::ToolCallPart,
    norte_core::tool::ToolProgress,
    norte_core::ToolOutput,
>;
/// Activity set specialized to `NorthDomain`.
pub type ActivitySet = raep_types::ActivitySet<NorthActivity>;
/// Execution observation specialized to `NorthDomain`.
pub type ExecutionObservation = raep_types::ExecutionObservation<NorthActivity>;
/// Execution observation payload specialized to `NorthDomain`.
pub type ExecutionObservationPayload = raep_types::ExecutionObservationPayload<NorthActivity>;
/// Interaction opened event specialized to `NorthDomain`.
pub type InteractionOpened = raep_types::InteractionOpened<NorthInteractionRequest>;
/// Interaction event specialized to `NorthDomain`.
pub type InteractionEvent = raep_types::InteractionEvent<NorthInteractionRequest>;
/// Marker for North's concrete RAEP domain composition (`NorthDomain`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NorthDomain;

impl Domain for NorthDomain {
    fn identity() -> Result<DomainIdentity, raep_types::IdentifierError> {
        Ok(DomainIdentity::new(
            ExtensionName::new("north.domain")?,
            raep_types::ContractVersion::new("3")?,
        ))
    }

    type Agent = NorthAgent;
    type AgentId = NorthAgentId;
    type Resource = NorthResource;
    type ResourceKind = NorthResourceKind;
    type SessionTarget = NorthSessionTarget;

    type MessageId = NorthMessageId;
    type Message = norte_core::Message;
    type MessageEvent = NorthMessageEvent;
    type Content = Vec<norte_core::Part>;
    type ContentPart = norte_core::Part;

    type ToolCallId = norte_core::CallId;
    type ToolCall = norte_core::ToolCallPart;
    type ToolProgress = norte_core::tool::ToolProgress;
    type ToolResult = norte_core::ToolOutput;

    type Reasoning = norte_core::ReasoningPart;
    type Usage = norte_core::Usage;
    type Activity = NorthActivity;

    type InteractionRequest = NorthInteractionRequest;
    type InteractionAnswer = NorthInteractionAnswer;
    type Presentation = UnsupportedPresentation;

    fn agent_id(agent: &Self::Agent) -> &Self::AgentId {
        &agent.id
    }

    fn resource_kind(resource: &Self::Resource) -> Self::ResourceKind {
        match resource {
            NorthResource::Agent(_) => NorthResourceKind::Agent,
            NorthResource::Message(_) => NorthResourceKind::Message,
        }
    }

    fn session_target_resource(
        target: &Self::SessionTarget,
    ) -> raep_types::ResourceRef<Self::Resource> {
        match target {
            NorthSessionTarget::Agent(id) => {
                raep_types::ResourceRef::Domain(NorthResource::Agent(id.clone()))
            }
            NorthSessionTarget::AgentWorkspace(_) | NorthSessionTarget::Service => {
                raep_types::ResourceRef::Server
            }
            NorthSessionTarget::Extension(extension) => {
                raep_types::ResourceRef::Extension(extension.clone())
            }
        }
    }

    // Reference extraction is complete by construction: no North native
    // message, content part or interaction answer type carries a
    // `ResourceRef<NorthResource>` field. Parts carry native identities
    // (call ids, media locators, vendor extension payloads) that are not
    // RAEP resources; opaque extension payloads are interpreted by the
    // extension that owns them, never as resource references here.
    fn message_resource_references(
        _: &Self::Message,
    ) -> Vec<raep_types::ResourceRef<Self::Resource>> {
        Vec::new()
    }

    fn content_resource_references(
        _: &Self::Content,
    ) -> Vec<raep_types::ResourceRef<Self::Resource>> {
        Vec::new()
    }

    fn content_part_resource_references(
        _: &Self::ContentPart,
    ) -> Vec<raep_types::ResourceRef<Self::Resource>> {
        Vec::new()
    }

    fn interaction_answer_resource_references(
        _: &Self::InteractionAnswer,
    ) -> Vec<raep_types::ResourceRef<Self::Resource>> {
        Vec::new()
    }

    // Support predicates mirror the negotiated mechanisms: native
    // content kinds are always representable, while extension parts and
    // extension interactions require the matching extension offer to
    // have been negotiated, exactly as RAEP delegates that check here.
    fn message_supported(message: &Self::Message, negotiated: &CapabilitySet) -> bool {
        Self::content_supported(&message.parts, negotiated)
    }

    fn content_supported(content: &Self::Content, negotiated: &CapabilitySet) -> bool {
        content
            .iter()
            .all(|part| Self::content_part_supported(part, negotiated))
    }

    fn content_part_supported(part: &Self::ContentPart, negotiated: &CapabilitySet) -> bool {
        match part {
            norte_core::Part::Extension(extension) => {
                ExtensionName::new(extension.namespace.clone())
                    .is_ok_and(|name| negotiated.contains_extension(&name))
            }
            norte_core::Part::ToolResult(result) => result
                .parts
                .iter()
                .all(|part| Self::content_part_supported(part, negotiated)),
            _ => true,
        }
    }

    fn interaction_request_supported(
        request: &Self::InteractionRequest,
        negotiated: &CapabilitySet,
    ) -> bool {
        match request {
            NorthInteractionRequest::Approval(message)
            | NorthInteractionRequest::Input(message) => {
                Self::message_supported(message, negotiated)
            }
            NorthInteractionRequest::Extension(extension) => {
                negotiated.contains_extension(&extension.name)
            }
        }
    }

    fn interaction_answer_supported(
        answer: &Self::InteractionAnswer,
        negotiated: &CapabilitySet,
    ) -> bool {
        match answer {
            NorthInteractionAnswer::Approval(_) => true,
            NorthInteractionAnswer::Input(message) => Self::message_supported(message, negotiated),
            NorthInteractionAnswer::Extension(extension) => {
                negotiated.contains_extension(&extension.name)
            }
        }
    }

    fn interaction_answer_route(_: &Self::InteractionAnswer) -> raep_types::InteractionRoute {
        raep_types::InteractionRoute::Application
    }
}
