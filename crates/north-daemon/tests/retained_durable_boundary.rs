//! B3-03 boundary witness: retained behavior operations fail closed on durable RAEP journals.
#![cfg(target_os = "linux")]

#[path = "../src/service/operations/admission.rs"]
mod admission;
#[path = "operations/idle.rs"]
mod idle;
#[allow(
    dead_code,
    reason = "shared retention module; this boundary witness only opens PersistentMemory with its result limits"
)]
#[path = "../src/retention.rs"]
mod retention;

use std::{
    error::Error,
    num::{NonZeroU64, NonZeroUsize},
    os::unix::fs::PermissionsExt,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use north_daemon::{RuntimeSettings, run_with_journal};
use north_domain::{
    AttachAccess, AttachRequest, CapabilitySet, ClientId, ContractVersion, Domain, Envelope,
    ErrorCode, ExtensionName, Frame, FrameId, Idempotency, InvocationId, InvocationMode,
    InvocationOutcome, InvokeRequest, Negotiate, NorthDomain, NorthSessionTarget,
    OperationContractId, OperationDescriptor, Request, ResourceKind, ResourceRef, Response, Scope,
    SessionTarget, SideEffect, StandardErrorCode, StandardScope,
};
use north_operation_api::{
    Behavior, InvocationView, OperationRegistrar, OperationRegistry, OperationSpec, RetentionSpec,
    RuntimeFuture, ScopeCheck, SupervisedWork,
};
use north_runtime::{Owner, PrincipalId, ScopeId};
use north_store_memory::PersistentMemory;
use raep_client::Client;
use raep_memory::PersistentJournal;
use raep_net::{Endpoint, NetworkCarrier};
use schemars::generate::SchemaSettings;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn Error>>;
const TOKEN: &str = "north-retained-durable-boundary-token-1";

struct RetainedOp {
    id: OperationContractId,
    calls: Arc<AtomicUsize>,
}

impl OperationSpec<NorthDomain> for RetainedOp {
    type Input = u32;
    type Output = u32;
    fn descriptor(&self) -> OperationDescriptor {
        OperationDescriptor {
            id: self.id.clone(),
            scope: Scope::Extension(self.id.name.clone()),
            title: "Retained Durable Boundary".into(),
            description: None,
            input_schema: SchemaSettings::draft2020_12()
                .into_generator()
                .into_root_schema_for::<u32>()
                .into(),
            output_schema: SchemaSettings::draft2020_12()
                .for_serialize()
                .into_generator()
                .into_root_schema_for::<u32>()
                .into(),
            resources: vec![ResourceKind::Session],
            requires: CapabilitySet::default(),
            side_effect: SideEffect::Mutating,
            mode: InvocationMode::Immediate,
            idempotency: Idempotency::RequestId,
        }
    }
}

impl SupervisedWork for RetainedOp {
    fn execute(
        &self,
        _: InvocationView,
        _: CancellationToken,
        input: u32,
    ) -> RuntimeFuture<'_, InvocationOutcome<u32>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move { Ok(InvocationOutcome::Returned(input)) })
    }
}

async fn exchange(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    req: Request,
) -> Check<Response> {
    client
        .send(Envelope::new(FrameId::generate(), 0, (), req))
        .await?;
    let Frame::Response(resp) = client.receive().await?.ok_or("eof")?.frame else {
        return Err("expected response".into());
    };
    Ok(resp.message)
}

#[derive(serde::Serialize)]
struct Call<'a> {
    attachment: &'a north_domain::AttachmentId,
    invocation: InvocationId,
    contract: &'a OperationContractId,
    resource: ResourceRef,
    input: u32,
}

async fn exercise_boundary(
    addr: std::net::SocketAddr,
    contract: OperationContractId,
    calls: &AtomicUsize,
) -> Check {
    let ep = Endpoint::new(&format!("http://{addr}"), TOKEN)?;
    let offer = Negotiate {
        client: ClientId::generate(),
        domain: NorthDomain::identity()?,
        capabilities: vec![],
    };
    let mut client = Client::connect(ep.websocket::<NorthDomain>().await?, offer, 16).await?;
    let Response::Attached(binding) = exchange(
        &mut client,
        Request::Attach(AttachRequest {
            target: SessionTarget::Create(NorthSessionTarget::Service),
            access: AttachAccess::AcquireController,
            invocation: InvocationId::generate(),
            after: None,
        }),
    )
    .await?
    else {
        return Err("expected attached".into());
    };
    let wire = serde_json::to_vec(&Call {
        attachment: &binding.attachment,
        invocation: InvocationId::generate(),
        contract: &contract,
        resource: ResourceRef::Session(binding.session),
        input: 7,
    })?;
    let request: InvokeRequest = serde_json::from_slice(&wire)?;
    let resp = exchange(&mut client, Request::Invoke(request)).await?;
    let Response::Rejected(err) = resp else {
        return Err(format!("expected rejected, got {resp:?}").into());
    };
    assert_eq!(
        err.code,
        ErrorCode::Standard(StandardErrorCode::Unsupported)
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    client.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn retained_operation_fails_closed_with_persistent_journal_before_effect() -> Check {
    let dir = tempfile::tempdir()?;
    let store_dir = dir.path().join("store");
    let journal_dir = dir.path().join("journal");
    std::fs::create_dir(&store_dir)?;
    std::fs::create_dir(&journal_dir)?;
    std::fs::set_permissions(&store_dir, std::fs::Permissions::from_mode(0o700))?;
    std::fs::set_permissions(&journal_dir, std::fs::Permissions::from_mode(0o700))?;

    let limits = retention::RetentionLimits::default();
    let store = PersistentMemory::open(&store_dir, Some(limits.result_limits()?))?;
    let journal = Arc::new(PersistentJournal::<NorthDomain>::open(
        &journal_dir,
        NonZeroUsize::new(64).unwrap_or(NonZeroUsize::MIN),
        NonZeroUsize::new(64).unwrap_or(NonZeroUsize::MIN),
    )?);

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    drop(listener);
    let owner = Owner::new(PrincipalId::new("owner")?, ScopeId::new("b3")?);
    let settings = RuntimeSettings {
        listen: addr,
        bearer: TOKEN.into(),
        owner: owner.clone(),
        parallelism: NonZeroUsize::new(2).unwrap_or(NonZeroUsize::MIN),
        recovery_bound: NonZeroUsize::new(8).unwrap_or(NonZeroUsize::MIN),
    };
    let contract = OperationContractId {
        name: ExtensionName::new("fixture.retained_durable")?,
        version: ContractVersion::new("1")?,
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let op = RetainedOp {
        id: contract.clone(),
        calls: calls.clone(),
    };
    let stop = CancellationToken::new();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let model = idle::Idle(
        norte_core::ModelRef::new(
            norte_core::ProviderId::new("test")?,
            norte_core::ModelId::new("idle")?,
        ),
        norte_core::GenerationCapabilities::default(),
    );
    let server = run_with_journal(
        settings,
        store,
        model,
        [0; 32],
        north_agents::empty_registry(),
        None,
        Some(journal),
        stop.clone().cancelled_owned(),
        move |supervisor| {
            let mut ops = OperationRegistry::new(2, 16_384, 16_384);
            let behavior = Behavior::new(Arc::new(admission::Admit {
                supervisor: supervisor.clone(),
                owner,
                revoked: CancellationToken::new(),
                retention: limits,
            }));
            OperationRegistrar::new(&mut ops, behavior)
                .register_retained(
                    op,
                    RetentionSpec {
                        max_bytes: NonZeroUsize::new(1024).unwrap_or(NonZeroUsize::MIN),
                        ttl_millis: NonZeroU64::new(60_000).unwrap_or(NonZeroU64::MIN),
                    },
                )
                .map_err(|_| "register failed")?;
            let _ = ready_tx.send(());
            Ok((ops, |check: &ScopeCheck| {
                matches!(
                    check.scope,
                    Scope::Standard(StandardScope::Discover) | Scope::Extension(_)
                )
            }))
        },
    );
    let client_task = async {
        let result = tokio::time::timeout(Duration::from_secs(10), async {
            ready_rx.await?;
            exercise_boundary(addr, contract, &calls).await
        })
        .await;
        stop.cancel();
        result
    };
    let joined = Box::pin(async { tokio::join!(server, client_task) });
    let (s, c) = tokio::time::timeout(Duration::from_secs(15), joined).await?;
    s?;
    c??;
    Ok(())
}
