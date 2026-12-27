//! Standard remote conversation operations over the real daemon/client
//! carrier, served by an in-memory test backend through the standard
//! adapter. The wire contract is the North standard; the backend is an
//! interchangeable test fixture, never part of the contract.
#![cfg(target_os = "linux")]
#![allow(
    clippy::disallowed_types,
    reason = "wire test compares the canonical JSON arguments produced by the model"
)]

use crate::common::FakeStore;
use norte_core::{
    ContinuityAdapter, GenerationCapabilities, Model, ModelRef, ModelRequest, ModelStream,
    no_continuity::NoContinuity,
};
use north_conversations::{
    ConversationId, ConversationName, ConversationOperationSource, ConversationStore,
    ConversationWriter, CreateConversation, ItemId, MessageEvidence, MessageProvenance, NewMessage,
    OperationId, Wait, service::adapter::StoreAdapter,
};
use north_domain::{
    AttachAccess, AttachRequest, Attachment, Envelope, Frame, FrameId, InvocationId,
    InvocationOutcome, InvokeRequest, NorthDomain, NorthSessionTarget, OperationContractId,
    Request, ResourceRef, Response, SessionTarget,
};
use north_operation_api::{
    Admission, Behavior, InvocationView, OperationRegistrar, OperationRegistry, RuntimeError,
    Scope, ScopeCheck, StandardScope,
};
use raep_client::Client;
use raep_net::NetworkCarrier;
use raep_ports::BoxFuture;
use serde::{Serialize, de::DeserializeOwned};
use std::{any::Any, sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

pub(super) type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;
pub(super) const TOKEN: &str = "loopback-test-conversation-operations-0001";
pub(super) const OPS: [&str; 9] = [
    "north.conversations.create",
    "north.conversations.list",
    "north.conversations.get",
    "north.conversations.read",
    "north.conversations.resolve",
    "north.conversations.rename",
    "north.conversations.fork",
    "north.conversations.revert",
    "north.conversations.delete",
];

pub(super) struct Idle(pub(super) ModelRef, pub(super) GenerationCapabilities);

#[async_trait::async_trait]
impl Model for Idle {
    fn reference(&self) -> &ModelRef {
        &self.0
    }
    fn capabilities(&self) -> &GenerationCapabilities {
        &self.1
    }
    fn continuity(&self) -> &dyn ContinuityAdapter {
        &NoContinuity
    }
    async fn stream(&self, _: ModelRequest) -> norte_core::Result<ModelStream> {
        Ok(Box::pin(futures_util::stream::empty()))
    }
}

/// Test admission: run supervised work inline. Production admission and
/// settlement are owned by the daemon composition, not by handlers.
struct DirectAdmission;

impl Admission for DirectAdmission {
    fn admit(
        &self,
        _invocation: InvocationView,
        _cancellation: CancellationToken,
        work: BoxFuture<'static, Box<dyn Any + Send>>,
    ) -> BoxFuture<'static, Result<Box<dyn Any + Send>, RuntimeError>> {
        Box::pin(async move { Ok(work.await) })
    }
}

pub(super) fn contract(name: &str) -> Check<OperationContractId> {
    Ok(OperationContractId {
        name: name.parse()?,
        version: "0.1.0".parse()?,
    })
}

pub(super) fn registry(
    store: Arc<dyn ConversationStore<Writer = ConversationWriter>>,
) -> Check<OperationRegistry> {
    let mut registry = OperationRegistry::new(9, 16_384, 16_384);
    let mut registrar =
        OperationRegistrar::new(&mut registry, Behavior::new(Arc::new(DirectAdmission)));
    let source = ConversationOperationSource::standard(store)?;
    source.register(&mut registrar)?;
    if registrar.failed() {
        return Err("conversation operation registration failed".into());
    }
    Ok(registry)
}

pub(super) fn permits(check: &ScopeCheck) -> bool {
    match (&check.scope, &check.resource) {
        (Scope::Standard(StandardScope::Discover), ResourceRef::Server) => true,
        (Scope::Extension(name), ResourceRef::Session(_)) => OPS.contains(&name.as_str()),
        _ => false,
    }
}

pub(super) async fn exchange(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    request: Request,
) -> Check<Response> {
    let id = client
        .send(Envelope::new(FrameId::generate(), 0, (), request))
        .await?;
    let Frame::Response(response) = client.receive().await?.ok_or("no reply")?.frame else {
        return Err("not a response".into());
    };
    assert_eq!(id, response.header.metadata.request);
    Ok(response.message)
}

#[derive(Serialize)]
struct Call<'a, I> {
    attachment: &'a north_domain::AttachmentId,
    invocation: InvocationId,
    contract: &'a OperationContractId,
    resource: ResourceRef,
    input: I,
}

pub(super) async fn invoke_raw<I: Serialize>(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    binding: &Attachment,
    contract: &OperationContractId,
    input: I,
) -> Check<Response> {
    invoke_raw_with(client, binding, contract, InvocationId::generate(), input).await
}

pub(super) async fn invoke_raw_with<I: Serialize>(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    binding: &Attachment,
    contract: &OperationContractId,
    invocation: InvocationId,
    input: I,
) -> Check<Response> {
    let wire = serde_json::to_vec(&Call {
        attachment: &binding.attachment,
        invocation,
        contract,
        resource: ResourceRef::Session(binding.session.clone()),
        input,
    })?;
    let request: InvokeRequest = serde_json::from_slice(&wire)?;
    exchange(client, Request::Invoke(request)).await
}

pub(super) async fn invoke<O: DeserializeOwned, I: Serialize>(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    binding: &Attachment,
    contract: &OperationContractId,
    input: I,
) -> Check<O> {
    let response = invoke_raw(client, binding, contract, input).await?;
    let Response::Invoked(InvocationOutcome::Returned(value)) = response else {
        return Err(format!(
            "expected returned invocation for {}: {}",
            contract.name,
            serde_json::to_string(&response)?
        )
        .into());
    };
    let bytes = serde_json::to_vec(&value)?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub(super) async fn invoke_with<O: DeserializeOwned, I: Serialize>(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    binding: &Attachment,
    contract: &OperationContractId,
    invocation: InvocationId,
    input: I,
) -> Check<O> {
    let Response::Invoked(InvocationOutcome::Returned(value)) =
        invoke_raw_with(client, binding, contract, invocation, input).await?
    else {
        return Err("expected returned invocation".into());
    };
    let bytes = serde_json::to_vec(&value)?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub(super) fn seed(
    service: &dyn ConversationStore<Writer = ConversationWriter>,
) -> Check<ConversationId> {
    let id = ConversationId::generate();
    service.create(
        CreateConversation {
            id,
            operation_id: OperationId::generate(),
            name: ConversationName::new("seeded")?,
            messages: vec![
                NewMessage {
                    id: ItemId::generate(),
                    message: norte_core::Message::user("one"),
                    provenance: MessageProvenance::User,
                    evidence: MessageEvidence::default(),
                },
                NewMessage {
                    id: ItemId::generate(),
                    message: crate::common::rich_message()?,
                    provenance: MessageProvenance::Model,
                    evidence: MessageEvidence::default(),
                },
                NewMessage {
                    id: ItemId::generate(),
                    message: norte_core::Message::user("three"),
                    provenance: MessageProvenance::User,
                    evidence: MessageEvidence::default(),
                },
            ],
        },
        &Wait::new(Duration::from_secs(5)),
    )?;
    Ok(id)
}

pub(super) fn seeded_store() -> Check<(
    Arc<dyn ConversationStore<Writer = ConversationWriter>>,
    ConversationId,
)> {
    let store = Arc::new(StoreAdapter::new(FakeStore::new()));
    let service: Arc<dyn ConversationStore<Writer = ConversationWriter>> = store;
    let id = seed(service.as_ref())?;
    Ok((service, id))
}

pub(super) async fn attach_service(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
) -> Check<Attachment> {
    let Response::Attached(binding) = exchange(
        client,
        Request::Attach(AttachRequest {
            target: SessionTarget::Create(NorthSessionTarget::Service),
            access: AttachAccess::AcquireController,
            invocation: InvocationId::generate(),
            after: None,
        }),
    )
    .await?
    else {
        return Err("expected session".into());
    };
    Ok(binding)
}
