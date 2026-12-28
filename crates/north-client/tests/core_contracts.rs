//! Contract tests for `NorthClient` over a deterministic mock `Carrier`.

#[allow(dead_code, reason = "shared mock carrier helpers used across tests")]
#[path = "mock/carrier.rs"]
mod mock;

use mock::{Check, MockCarrier, SharedSent, event_frame, new_attachment, reply_frame};
use north_client::{
    ClientConfig, ClientCoreError, DeliveryItem, FixedClock, InstanceCatalog, NorthClient,
    RawInvocation, SubmissionRequest, TypedInvocation,
};
use north_domain::{
    AdvertisedCapability, Attachment, CapabilitySet, ContractVersion, DiscoveryResult,
    ExecutionAccepted, ExecutionId, ExtensionName, HelloLimits, Idempotency, InteractionId,
    InvocationMode, InvocationOutcome, Message, NorthAgent, NorthAgentId, NorthInteractionAnswer,
    NorthMessageId, NorthSessionTarget, OperationContractId, OperationDescriptor, ProtocolError,
    Request, ResourceKind, ResourceRef, Response, Scope, StandardCapability, StandardErrorCode,
};
use north_selection::BindingAlias;
use serde::{Deserialize, Serialize};
use std::num::NonZeroUsize;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct EchoInput {
    count: u32,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct EchoOutput {
    doubled: u32,
}

fn descriptor(contract: &OperationContractId) -> Check<OperationDescriptor> {
    Ok(OperationDescriptor {
        id: contract.clone(),
        scope: Scope::Extension(contract.name.clone()),
        title: "Echo".to_owned(),
        description: None,
        input_schema: serde_json::from_str("null")?,
        output_schema: serde_json::from_str("null")?,
        resources: vec![ResourceKind::Session],
        requires: CapabilitySet::new(),
        side_effect: north_domain::SideEffect::ReadOnly,
        mode: InvocationMode::Immediate,
        idempotency: Idempotency::Natural,
    })
}

fn make_carrier(
    binding: Attachment,
    exec_id: ExecutionId,
    contract: OperationContractId,
    interaction_id: InteractionId,
    desc: OperationDescriptor,
) -> Check<MockCarrier> {
    let offered = vec![
        AdvertisedCapability::Known(StandardCapability::Steering),
        AdvertisedCapability::Known(StandardCapability::StreamingInput),
    ];
    let session = binding.session.clone();
    let stream = binding.stream.clone();
    let msg_id = NorthMessageId::generate();
    Ok(MockCarrier::new(SharedSent::default())
        .with_capabilities(offered)?
        .with_responder(move |req| match &req.message {
            Request::Discover(_) => vec![reply_frame(
                &req.header.id,
                Response::Discovery(DiscoveryResult {
                    agents: vec![],
                    operations: vec![desc.clone()],
                }),
            )],
            Request::Attach(_) => vec![reply_frame(
                &req.header.id,
                Response::Attached(binding.clone()),
            )],
            Request::Submit(_) => vec![
                event_frame(
                    &session,
                    &stream,
                    1,
                    Some(req.header.id.clone()),
                    mock::msg_opened(&exec_id, &msg_id),
                ),
                reply_frame(
                    &req.header.id,
                    Response::Accepted(ExecutionAccepted {
                        execution: exec_id.clone(),
                    }),
                ),
            ],
            Request::Invoke(inv) => {
                let raw = inv.contract == contract
                    && serde_json::to_string(&inv.input)
                        .unwrap_or_default()
                        .contains("42");
                let out = if raw {
                    "{\"doubled\":84}"
                } else {
                    "{\"doubled\":14}"
                };
                match serde_json::from_str(out) {
                    Ok(value) => vec![reply_frame(
                        &req.header.id,
                        Response::Invoked(InvocationOutcome::Returned(value)),
                    )],
                    Err(_) => vec![],
                }
            }
            Request::Cancel(c) => vec![reply_frame(
                &req.header.id,
                Response::CancellationRequested(c.execution.clone()),
            )],
            Request::RespondInteraction(_) => vec![reply_frame(
                &req.header.id,
                Response::InteractionReceived(interaction_id.clone()),
            )],
            Request::Steer(steer) => vec![reply_frame(
                &req.header.id,
                Response::Steered(raep_client::types::SteeringUpdate {
                    execution: exec_id.clone(),
                    invocation: steer.invocation.clone(),
                    state: raep_client::types::SteeringState::Accepted,
                }),
            )],
            Request::StreamInput(inp) => vec![reply_frame(
                &req.header.id,
                Response::InputReceived(inp.message.clone()),
            )],
            Request::Detach(d) => vec![reply_frame(
                &req.header.id,
                Response::Detached(d.attachment.clone()),
            )],
            Request::Resource(_) => vec![reply_frame(
                &req.header.id,
                Response::Rejected(ProtocolError {
                    code: north_domain::ErrorCode::Standard(StandardErrorCode::Forbidden),
                    message: "denied".to_owned(),
                    replay_gap: None,
                }),
            )],
            _ => vec![],
        }))
}

#[test]
fn catalog_rejects_duplicate_contracts_and_checks_resources() -> Check {
    let contract = OperationContractId {
        name: ExtensionName::new("example.echo")?,
        version: ContractVersion::new("1")?,
    };
    let agent_id = NorthAgentId::new("helper")?;
    let base = DiscoveryResult {
        agents: vec![north_domain::AgentDescriptor {
            agent: NorthAgent {
                id: agent_id.clone(),
                name: "Helper".to_owned(),
                description: None,
            },
            resources: vec![ResourceRef::Domain(north_domain::NorthResource::Agent(
                agent_id.clone(),
            ))],
        }],
        operations: vec![descriptor(&contract)?],
    };
    let limits = HelloLimits {
        max_frame_bytes: 1024,
        replay_buffer_events: 16,
    };
    let catalog = InstanceCatalog::new(base.clone(), CapabilitySet::new(), limits.clone());
    assert!(catalog.agent(&agent_id).is_some());
    assert!(catalog.operation(&contract).is_some());
    assert!(catalog.supports_resource(&contract, &ResourceKind::Session));
    assert!(!catalog.supports_resource(&contract, &ResourceKind::Server));
    let mut dup = base;
    dup.operations.push(descriptor(&contract)?);
    assert!(
        InstanceCatalog::new(dup, CapabilitySet::new(), limits)
            .operation(&contract)
            .is_none()
    );
    Ok(())
}

async fn run_lifecycle(
    client: &mut NorthClient<MockCarrier, FixedClock>,
    binding: &Attachment,
    exec_id: &ExecutionId,
    contract: &OperationContractId,
    interaction_id: &InteractionId,
) -> Check {
    assert_eq!(client.discover().await?.operations().len(), 1);
    let attached = client.create_session(NorthSessionTarget::Service).await?;
    assert_eq!(attached.session, binding.session);
    let submission =
        SubmissionRequest::new(Message::user("hello")).with_binding(BindingAlias::new("primary")?);
    assert_eq!(client.submit(submission).await?, *exec_id);
    let Some(DeliveryItem::Event(ev)) = client.next_delivery().await? else {
        return Err("expected buffered early event".into());
    };
    assert_eq!(ev.sequence(), 1);
    client.confirm(ev.confirm)?;
    assert!(client.acknowledge().await?.is_some());
    let typed: InvocationOutcome<EchoOutput> = client
        .invoke_typed(TypedInvocation::new(
            contract.clone(),
            ResourceRef::Session(binding.session.clone()),
            EchoInput { count: 7 },
        ))
        .await?;
    assert_eq!(
        typed,
        InvocationOutcome::Returned(EchoOutput { doubled: 14 })
    );
    let raw = client
        .invoke_raw(RawInvocation::with_default_limit(
            contract.clone(),
            ResourceRef::Session(binding.session.clone()),
            r#"{"count":42}"#,
        )?)
        .await?;
    assert_eq!(
        raw,
        InvocationOutcome::Returned(r#"{"doubled":84}"#.to_owned())
    );
    assert_eq!(client.cancel(exec_id.clone()).await?, *exec_id);
    assert_eq!(
        client
            .respond_interaction(
                interaction_id.clone(),
                NorthInteractionAnswer::Approval(true)
            )
            .await?,
        *interaction_id
    );
    client
        .steer(
            exec_id.clone(),
            vec![north_domain::Part::Text(north_domain::TextPart::new("go"))],
        )
        .await?;
    let mid = NorthMessageId::generate();
    let chunk = north_domain::InputChunk::Part(north_domain::Part::Text(
        north_domain::TextPart::new("chunk"),
    ));
    assert_eq!(client.stream_input(mid.clone(), 0, chunk).await?, mid);
    let err = client
        .read_resource(ResourceRef::Server)
        .await
        .err()
        .ok_or("expected rejection")?;
    assert!(matches!(
        err,
        ClientCoreError::Rejected(ref rej)
            if rej.standard_code() == Some(StandardErrorCode::Forbidden)
    ));
    assert_eq!(client.detach().await?, binding.attachment);
    client.shutdown().await?;
    Ok(())
}

#[test]
fn full_lifecycle_early_events_typed_and_raw_invoke_and_confirm() -> Check {
    let binding = new_attachment();
    let exec_id = ExecutionId::generate();
    let contract = OperationContractId {
        name: ExtensionName::new("example.echo")?,
        version: ContractVersion::new("1")?,
    };
    let interaction_id = InteractionId::generate();
    let desc = descriptor(&contract)?;
    let carrier = make_carrier(
        binding.clone(),
        exec_id.clone(),
        contract.clone(),
        interaction_id.clone(),
        desc,
    )?;
    let config = ClientConfig::default()
        .with_confirm_window(NonZeroUsize::new(8).unwrap_or(NonZeroUsize::MIN))
        .offer(AdvertisedCapability::Known(StandardCapability::Steering))
        .offer(AdvertisedCapability::Known(
            StandardCapability::StreamingInput,
        ));
    mock::block_on(async {
        let mut client = NorthClient::connect(carrier, config, FixedClock::new(100)).await?;
        run_lifecycle(&mut client, &binding, &exec_id, &contract, &interaction_id).await
    })
}
