//! A typed host read over the public daemon, not a product operation.
use super::*;
use north_runtime::{
    Admission, Cursor, ExecutionId, Fingerprint, Observation, Outcome, RequestKey, ResultContract,
    ResultTtl, RetentionPolicy, Submission,
    supervisor::{Supervisor, admit_behavior},
};
use north_store_memory::Memory;
use std::{num::NonZeroU32, sync::OnceLock};
use tokio::sync::oneshot;

#[path = "retained/handler.rs"]
pub(super) mod handler;
use handler::{BoundRead, ResultRead};

#[tokio::test]
async fn retained_result_is_read_from_a_fresh_authorized_attachment() -> Check {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let listen = listener.local_addr()?;
    drop(listener);
    let endpoint = Endpoint::new(&format!("http://{listen}"), TOKEN)?;
    let owner = Owner::new(PrincipalId::new("owner")?, ScopeId::new("local")?);
    let settings = RuntimeSettings {
        listen,
        bearer: TOKEN.into(),
        owner: owner.clone(),
        parallelism: NonZeroUsize::MIN,
        recovery_bound: NonZeroUsize::MIN,
    };
    let fixture = Fixture::new()?;
    let mut operations = OperationRegistry::new(1, 16_384, 16_384);
    operations.register(ResultRead {
        contract: fixture.contract.clone(),
        current: fixture.current.clone(),
        reads: fixture.reads.clone(),
        owner: owner.clone(),
    })?;
    let (host, startup) = oneshot::channel();
    let stop = CancellationToken::new();
    let grant = fixture.grant.clone();
    let permitted = fixture.contract.clone();
    let model = ModelRef::new(ProviderId::new("fixture")?, ModelId::new("idle")?);
    let server = run(
        settings,
        Memory::new(),
        Idle(model, GenerationCapabilities::default()),
        [0; 32],
        stop.clone().cancelled_owned(),
        move |supervisor| {
            host.send(supervisor.clone())
                .map_err(|_| "trusted host unavailable")?;
            Ok((operations, move |check: &ScopeCheck| {
                !grant.is_cancelled() && check.operation.as_ref() == Some(&permitted)
            }))
        },
    );
    let client = async {
        let result = tokio::time::timeout(Duration::from_secs(5), async {
            fixture.exercise(endpoint, startup.await?, owner).await
        })
        .await;
        stop.cancel();
        result?
    };
    let joined = Box::pin(async { tokio::join!(server, client) });
    let (server, client) = tokio::time::timeout(Duration::from_secs(15), joined).await?;
    server?;
    client
}

struct Fixture {
    grant: CancellationToken,
    current: Arc<OnceLock<BoundRead>>,
    starts: Arc<AtomicUsize>,
    reads: Arc<AtomicUsize>,
    contract: OperationContractId,
}

impl Fixture {
    fn new() -> Check<Self> {
        Ok(Self {
            grant: CancellationToken::new(),
            current: Arc::new(OnceLock::new()),
            starts: Arc::new(AtomicUsize::new(0)),
            reads: Arc::new(AtomicUsize::new(0)),
            contract: OperationContractId {
                name: ExtensionName::new("fixture.result.read")?,
                version: ContractVersion::new("1")?,
            },
        })
    }

    async fn exercise(
        &self,
        endpoint: Endpoint,
        supervisor: Supervisor<Memory>,
        owner: Owner,
    ) -> Check {
        let mut first = connect(&endpoint).await?;
        let agent = discover(&mut first, &self.contract).await?;
        let binding = attach(&mut first, agent.clone()).await?;
        let id = ExecutionId::new("retained-execution")?;
        let release = self.start(&supervisor, &owner, &binding, &id).await?;
        first.shutdown().await?;

        let mut fresh = connect(&endpoint).await?;
        let resumed = resume(&mut fresh, &binding.session).await?;
        assert_ne!(resumed.attachment, binding.attachment);
        self.expect_answer(&mut fresh, &resumed, &id, None).await?;
        release
            .send(())
            .map_err(|()| "behavior stopped before completion")?;
        terminal(&supervisor, &owner, &id).await?;
        self.expect_answer(&mut fresh, &resumed, &id, Some(42))
            .await?;

        let mut other = connect(&endpoint).await?;
        let unrelated = attach(&mut other, agent).await?;
        assert_ne!(unrelated.session, resumed.session);
        self.expect_denied(&mut other, &unrelated, &id, StandardErrorCode::NotFound)
            .await?;
        other.shutdown().await?;

        let reads = self.reads.load(Ordering::SeqCst);
        assert_eq!(reads, 3);
        self.grant.cancel();
        self.expect_denied(&mut fresh, &resumed, &id, StandardErrorCode::Forbidden)
            .await?;
        assert_eq!(self.reads.load(Ordering::SeqCst), reads);
        assert_eq!(self.starts.load(Ordering::SeqCst), 1);
        fresh.shutdown().await?;
        Ok(())
    }

    async fn start(
        &self,
        supervisor: &Supervisor<Memory>,
        owner: &Owner,
        binding: &Attachment,
        id: &ExecutionId,
    ) -> Check<oneshot::Sender<()>> {
        let session = north_runtime::SessionId::new(binding.session.as_str())?;
        let reader = supervisor.retained_result_reader(
            owner,
            Some(session.clone()),
            id.clone(),
            self.grant.clone(),
        )?;
        self.current
            .set(BoundRead {
                session: binding.session.clone(),
                execution: id.clone(),
                reader,
            })
            .map_err(|_| "result grant already bound")?;
        let policy = RetentionPolicy::new(
            ResultContract::new("fixture.answer", NonZeroU32::MIN)?,
            ResultTtl::new(60_000)?,
            std::num::NonZeroUsize::MIN.saturating_add(16_383),
        );
        let submission = Submission::new(
            Some(session),
            RequestKey::new("trusted-local-start")?,
            Fingerprint::new("fixture:answer:42:retained:v1")?,
            id.clone(),
        )
        .with_retention(policy);
        let starts = self.starts.clone();
        let (release, ready) = oneshot::channel();
        let (receipt, transient) = admit_behavior(supervisor, owner, submission, |_, _, scope| {
            let staging = scope.retain_result()?;
            Ok::<_, north_runtime::supervisor::SupervisionError<std::convert::Infallible>>(
                async move {
                    starts.fetch_add(1, Ordering::SeqCst);
                    ready.await.ok()?;
                    let bytes = 42_u16.to_be_bytes();
                    if bytes.len() > staging.max_encoded_bytes().get() {
                        return None;
                    }
                    staging.stage(Box::new(bytes)).ok()
                },
            )
        })
        .await?;
        assert_eq!(receipt, Admission::Fresh(id.clone()));
        drop(transient.ok_or("missing transient output")?);
        Ok(release)
    }

    async fn expect_answer(
        &self,
        client: &mut Client<NetworkCarrier>,
        binding: &Attachment,
        id: &ExecutionId,
        expected: Option<u16>,
    ) -> Check {
        let response = invoke(
            client,
            binding,
            &self.contract,
            &binding.session,
            id.as_str(),
        )
        .await?;
        let Response::Invoked(InvocationOutcome::Returned(answer)) = response else {
            return Err(format!("missing retained answer: {response:?}").into());
        };
        assert_eq!(
            serde_json::from_slice::<Option<u16>>(&serde_json::to_vec(&answer)?)?,
            expected
        );
        Ok(())
    }

    async fn expect_denied(
        &self,
        client: &mut Client<NetworkCarrier>,
        binding: &Attachment,
        id: &ExecutionId,
        code: StandardErrorCode,
    ) -> Check {
        let response = invoke(
            client,
            binding,
            &self.contract,
            &binding.session,
            id.as_str(),
        )
        .await?;
        assert!(
            matches!(response, Response::Rejected(error) if error.code == ErrorCode::Standard(code))
        );
        Ok(())
    }
}

async fn connect(endpoint: &Endpoint) -> Check<Client<NetworkCarrier>> {
    Ok(Client::connect(
        endpoint.websocket().await?,
        Negotiate {
            client: ClientId::generate(),
            capabilities: vec![],
        },
        16,
    )
    .await?)
}

async fn discover(
    client: &mut Client<NetworkCarrier>,
    contract: &OperationContractId,
) -> Check<raep_types::AgentId> {
    let Response::Discovery(catalog) =
        exchange(client, Request::Discover(DiscoverRequest {})).await?
    else {
        return Err("no discovery response".into());
    };
    let [agent] = catalog.agents.as_slice() else {
        return Err("expected one agent".into());
    };
    let [descriptor] = catalog.operations.as_slice() else {
        return Err("expected one retained read".into());
    };
    assert_eq!(&descriptor.id, contract);
    Ok(agent.id.clone())
}

async fn resume(client: &mut Client<NetworkCarrier>, session: &SessionId) -> Check<Attachment> {
    let request = AttachRequest {
        target: SessionTarget::Existing(session.clone()),
        access: AttachAccess::Observe,
        invocation: InvocationId::generate(),
        after: None,
    };
    match exchange(client, Request::Attach(request)).await? {
        Response::Attached(binding) => {
            assert_eq!(&binding.session, session);
            Ok(binding)
        }
        response => Err(format!("fresh attach rejected: {response:?}").into()),
    }
}

async fn terminal(host: &Supervisor<Memory>, owner: &Owner, id: &ExecutionId) -> Check {
    let reader = host.observations();
    let (cursor, first) = reader
        .next(owner, id, Cursor::new(0))
        .await?
        .ok_or("no start")?;
    assert_eq!(first, Observation::Started);
    let (_, last) = reader.next(owner, id, cursor).await?.ok_or("no terminal")?;
    assert_eq!(last, Observation::Terminal(Outcome::Completed));
    Ok(())
}
