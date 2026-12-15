//! A private fixture, not a general CLI grammar. The caller supplies an exact
//! contract and compile-time types; a matching descriptor never grants access.
use super::{Check, input_schema, output_schema};
use raep_client::Client;
use raep_net::{Endpoint, NetworkCarrier};
use raep_types::{
    AttachAccess, AttachRequest, Attachment, CapabilitySet, ClientId, ContractVersion,
    DiscoverRequest, Envelope, ErrorCode, ExtensionName, Frame, FrameId, Idempotency, InvocationId,
    InvocationMode, InvocationOutcome, InvokeRequest, Negotiate, OperationContractId,
    OperationDescriptor, Request, ResourceKind, ResourceRef, Response, Scope, SessionTarget,
    SideEffect, StandardErrorCode,
};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

async fn exchange(client: &mut Client<NetworkCarrier>, request: Request) -> Check<Response> {
    let id = client
        .send(Envelope::new(FrameId::generate(), 0, (), request))
        .await?;
    let Frame::Response(response) = client.receive().await?.ok_or("no reply")?.frame else {
        return Err("not a response".into());
    };
    assert_eq!(id, response.header.metadata.request);
    Ok(response.message)
}

#[derive(serde::Serialize)]
struct Call<'a, I> {
    attachment: &'a raep_types::AttachmentId,
    invocation: InvocationId,
    contract: &'a OperationContractId,
    resource: ResourceRef,
    input: I,
}

async fn invoke<I: serde::Serialize>(
    client: &mut Client<NetworkCarrier>,
    binding: &Attachment,
    contract: &OperationContractId,
    input: I,
) -> Check<Response> {
    // Keep fixture data typed up to the upstream request codec.
    let wire = serde_json::to_vec(&Call {
        attachment: &binding.attachment,
        invocation: InvocationId::generate(),
        contract,
        resource: ResourceRef::Session(binding.session.clone()),
        input,
    })?;
    let request: InvokeRequest = serde_json::from_slice(&wire)?;
    exchange(client, Request::Invoke(request)).await
}

// Deliberately strict for a shared codec, not a schema equivalence algorithm.
fn select<I: JsonSchema, O: JsonSchema>(
    catalog: &[OperationDescriptor],
    id: &OperationContractId,
) -> Check {
    let mut matches = catalog.iter().filter(|op| op.id == *id);
    let op = matches.next().ok_or("missing exact contract")?;
    if matches.next().is_some()
        || op.scope != Scope::Extension(id.name.clone())
        || op.resources.as_slice() != [ResourceKind::Session]
        || op.requires != CapabilitySet::new()
        || op.side_effect != SideEffect::ReadOnly
        || op.mode != InvocationMode::Immediate
        || op.idempotency != Idempotency::Natural
        || op.input_schema != input_schema::<I>()
        || op.output_schema != output_schema::<O>()
    {
        return Err("ambiguous or incompatible contract".into());
    }
    Ok(())
}

async fn read<I: JsonSchema + serde::Serialize, O: JsonSchema + DeserializeOwned>(
    client: &mut Client<NetworkCarrier>,
    binding: &Attachment,
    catalog: &[OperationDescriptor],
    id: &OperationContractId,
    input: I,
) -> Check<Result<O, ErrorCode>> {
    select::<I, O>(catalog, id)?;
    match invoke(client, binding, id, input).await? {
        Response::Invoked(InvocationOutcome::Returned(value)) => Ok(Ok(O::deserialize(value)?)),
        Response::Rejected(error) => Ok(Err(error.code)),
        _ => Err("unexpected reply to an immediate read".into()),
    }
}

fn contract(name: &str, version: &str) -> Check<OperationContractId> {
    Ok(OperationContractId {
        name: ExtensionName::new(name)?,
        version: ContractVersion::new(version)?,
    })
}

fn reject_incompatible(ops: &[OperationDescriptor], count: &OperationContractId) -> Check {
    let missing = contract("fixture.count", "2")?;
    assert!(select::<String, usize>(ops, &missing).is_err());
    assert!(select::<bool, usize>(ops, count).is_err());
    assert!(select::<String, String>(ops, count).is_err());
    let original = ops
        .iter()
        .find(|op| op.id == *count)
        .ok_or("missing count")?;
    let rejected =
        |entries: &[OperationDescriptor]| select::<String, usize>(entries, count).is_err();
    assert!(!rejected(std::slice::from_ref(original)));
    assert!(rejected(&[original.clone(), original.clone()]));
    let mut wrong_scope = original.clone();
    wrong_scope.scope = Scope::Extension(ExtensionName::new("fixture.other")?);
    assert!(rejected(&[wrong_scope]));
    let mut wrong_resource = original.clone();
    wrong_resource.resources = vec![ResourceKind::Agent];
    assert!(rejected(&[wrong_resource]));
    let mut write = original.clone();
    write.side_effect = SideEffect::Mutating;
    assert!(rejected(&[write]));
    let mut asynchronous = original.clone();
    asynchronous.mode = InvocationMode::Asynchronous;
    assert!(rejected(&[asynchronous]));
    Ok(())
}

async fn verify_reads(
    client: &mut Client<NetworkCarrier>,
    binding: &Attachment,
    ops: &[OperationDescriptor],
    allowed: &AtomicBool,
) -> Check {
    let count = contract("fixture.count", "1")?;
    let even = contract("fixture.even", "1")?;
    let label = contract("fixture.label", "1")?;
    reject_incompatible(ops, &count)?;
    assert_eq!(
        read::<_, usize>(client, binding, ops, &count, String::from("abc")).await?,
        Ok(3)
    );
    assert_eq!(
        read::<_, bool>(client, binding, ops, &even, 12_u16).await?,
        Ok(true)
    );
    assert_eq!(
        read::<_, String>(client, binding, ops, &label, false).await?,
        Ok(String::from("false"))
    );
    // Bypass the consumer's preflight to verify independent server validation.
    assert!(matches!(
        invoke(client, binding, &count, true).await?,
        Response::Rejected(error) if error.code == ErrorCode::Standard(StandardErrorCode::MalformedRequest)
    ));
    allowed.store(false, Ordering::SeqCst);
    assert_eq!(
        read::<_, usize>(client, binding, ops, &count, String::from("abc")).await?,
        Err(ErrorCode::Standard(StandardErrorCode::Forbidden))
    );
    Ok(())
}

pub(super) async fn exercise(
    endpoint: Endpoint,
    allowed: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
) -> Check {
    let mut client = Client::connect(
        endpoint.websocket().await?,
        Negotiate {
            client: ClientId::generate(),
            capabilities: vec![],
        },
        16,
    )
    .await?;
    let Response::Discovery(mut catalog) =
        exchange(&mut client, Request::Discover(DiscoverRequest {})).await?
    else {
        return Err("missing discovery".into());
    };
    let [agent] = catalog.agents.as_slice() else {
        return Err("expected one agent".into());
    };
    assert_eq!(catalog.operations.len(), 3);
    catalog.operations.reverse();
    let attach = AttachRequest {
        target: SessionTarget::Create(agent.id.clone()),
        access: AttachAccess::AcquireController,
        invocation: InvocationId::generate(),
        after: None,
    };
    let Response::Attached(binding) = exchange(&mut client, Request::Attach(attach)).await? else {
        return Err("expected session".into());
    };
    verify_reads(&mut client, &binding, &catalog.operations, &allowed).await?;
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    client.shutdown().await?;
    Ok(())
}
