//! Integrated North (`PersistentMemory`) + RAEP (`PersistentJournal`) crash-before-ACK
//! recovery test: simulates a process crash after RAEP durably appends a terminal
//! observation but before `ExecutionObservationPort::acknowledge` reaches North.
#![cfg(target_os = "linux")]

use std::{
    num::NonZeroUsize,
    path::PathBuf,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use norte_core::{
    ContinuityAdapter, GenerationCapabilities, Model, ModelId, ModelRef, ModelRequest, ModelStream,
    ProviderId, no_continuity::NoContinuity,
};
use north_daemon::{RuntimeSettings, run_with_journal};
use north_domain::{
    AttachAccess, AttachRequest, ClientId, Domain, Envelope, Event, EventPosition, ExecutionId,
    ExecutionLifecycle, ExecutionObservation, ExecutionObservationPayload, ExecutionOutcome, Frame,
    FrameId, InvocationId, Message, Negotiate, NorthDomain, Request, Response, Sequence, SessionId,
    SessionTarget, StreamId, StreamPosition,
};
use north_operation_api::OperationRegistry;
use north_runtime::{
    AdmissionGeneration, Change, Fingerprint, Outcome, Owner, PrincipalId, RequestKey, ScopeId,
    Store, StoreError, Submission, supervisor::GenerationPolicy,
};
use north_store_memory::PersistentMemory;
use raep_client::Client;
use raep_memory::PersistentJournal;
use raep_net::Endpoint;
use raep_ports::{DurableSessionJournal, JournalEntry, ObservationCursor, OperationReservation};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;
const TOKEN: &str = "loopback-test-integrated-b4-ack-tok";

struct UnusedModel(ModelRef, GenerationCapabilities);

#[async_trait::async_trait]
impl Model for UnusedModel {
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

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Check<Self> {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("b4-ack-{label}-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn nz(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).unwrap_or(NonZeroUsize::MIN)
}

async fn seed_crash_state(
    store_dir: &std::path::Path,
    journal_dir: &std::path::Path,
    owner: &Owner,
    session: &north_runtime::SessionId,
    exec: &north_runtime::ExecutionId,
) -> Check {
    let store = PersistentMemory::open(store_dir, None)?;
    store
        .create_in_generation(
            owner,
            &RequestKey::new("sess-k")?,
            &Fingerprint::new("sess-fp")?,
            session,
            AdmissionGeneration::INITIAL,
        )
        .await?;
    let req = Submission::new(
        Some(session.clone()),
        RequestKey::new("exec-k")?,
        Fingerprint::new("exec-fp")?,
        exec.clone(),
    )
    .with_generation(AdmissionGeneration::INITIAL)
    .with_observation_ack();
    let _ = store.admit(owner, &req).await?;
    let snap = store.snapshot(owner, exec).await?;
    let snap = store
        .change(owner, exec, snap.revision(), Change::Start)
        .await?;
    store
        .change(
            owner,
            exec,
            snap.revision(),
            Change::Settle(Outcome::Cancelled),
        )
        .await?;
    let wm = store
        .generation_watermarks(owner)
        .await?
        .ok_or("missing watermarks")?;
    assert_eq!(wm.unacknowledged_observations.len(), 1);
    assert!(matches!(
        store
            .retire_session_generation(owner, session, AdmissionGeneration::new(1))
            .await,
        Err(StoreError::Conflict)
    ));
    drop(store);
    seed_journal(journal_dir, session, exec).await
}

async fn seed_journal(
    journal_dir: &std::path::Path,
    session: &north_runtime::SessionId,
    exec: &north_runtime::ExecutionId,
) -> Check {
    let journal = PersistentJournal::<NorthDomain>::open(journal_dir, nz(16), nz(16))?;
    let lease = journal.acquire(session.as_str(), "crashed", 5_000).await?;
    let tok = lease.fencing_token;
    let sid = SessionId::new(session.as_str())?;
    let eid = ExecutionId::new(exec.as_str())?;
    let key = raep_core::OperationKey::new(
        raep_types::Principal {
            subject: raep_types::SubjectId::new("alice")?,
            tenant: None,
        },
        north_domain::ResourceRef::Session(sid.clone()),
        InvocationId::generate(),
    );
    let fp = raep_core::Fingerprint::new([5; 32]);
    let res = OperationReservation {
        allow_effect: true,
        session: sid.clone(),
        key: key.clone(),
        fingerprint: fp.clone(),
        now_millis: 1,
        retention_millis: 60_000,
        intent: raep_ports::OperationIntent::Submission {
            input: Box::new(Message::user("crash")),
            negotiated: north_domain::CapabilitySet::new(),
        },
        retry_with_stable_key: false,
    };
    journal.reserve_operation(&res, tok).await?;
    let accepted = Response::Accepted(north_domain::ExecutionAccepted {
        execution: eid.clone(),
    });
    journal
        .settle_operation(&sid, &key, &fp, &accepted, 1, tok)
        .await?;
    let pos = EventPosition {
        session: sid,
        position: StreamPosition {
            stream: StreamId::generate(),
            sequence: Sequence::new(1).ok_or("seq")?,
        },
        request: Some(FrameId::generate()),
    };
    let done = Event::Execution(ExecutionObservationPayload {
        execution_id: eid,
        observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
            outcome: ExecutionOutcome::Cancelled,
        }),
    });
    let entry = JournalEntry {
        domain: NorthDomain::identity()?,
        envelope: Envelope::new(FrameId::generate(), 1, pos, done),
        operation: Some(key),
        cursor: Some(ObservationCursor::new("c-term".to_owned())?),
    };
    journal.append(entry, tok).await?;
    journal.release(&lease).await?;
    Ok(())
}

#[tokio::test]
async fn restart_flushes_raep_pending_ack_and_unblocks_north_retirement() -> Check {
    let root = TempDir::new("ack-recovery")?;
    let store_dir = root.0.join("store");
    let journal_dir = root.0.join("journal");
    std::fs::create_dir_all(&store_dir)?;
    std::fs::create_dir_all(&journal_dir)?;
    let owner = Owner::new(PrincipalId::new("alice")?, ScopeId::new("b4")?);
    let session = north_runtime::SessionId::new("sess-ack-1")?;
    let exec = north_runtime::ExecutionId::new("exec-ack-1")?;
    seed_crash_state(&store_dir, &journal_dir, &owner, &session, &exec).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let listen = listener.local_addr()?;
    drop(listener);
    let settings = RuntimeSettings {
        listen,
        bearer: TOKEN.to_owned(),
        owner: owner.clone(),
        parallelism: nz(2),
        recovery_bound: nz(8),
    };
    let model = UnusedModel(
        ModelRef::new(ProviderId::new("test")?, ModelId::new("unused")?),
        GenerationCapabilities::default(),
    );
    let store = PersistentMemory::open(&store_dir, None)?;
    let journal = Arc::new(PersistentJournal::<NorthDomain>::open(
        &journal_dir,
        nz(16),
        nz(16),
    )?);
    let stop = CancellationToken::new();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn({
        let stop = stop.clone();
        async move {
            run_with_journal(
                settings,
                store,
                model,
                [2; 32],
                north_agents::empty_registry(),
                Some(GenerationPolicy::default()),
                Some(journal),
                stop.cancelled_owned(),
                |_| {
                    let _ = ready_tx.send(());
                    Ok((
                        OperationRegistry::new(16, 1024, 1024),
                        |_: &north_operation_api::ScopeCheck| false,
                    ))
                },
            )
            .await
            .map_err(|error| error.to_string())
        }
    });
    ready_rx.await?;

    let endpoint = Endpoint::new(&format!("http://{listen}"), TOKEN)?;
    let offer = Negotiate {
        client: ClientId::generate(),
        domain: NorthDomain::identity()?,
        capabilities: vec![raep_types::AdvertisedCapability::Known(
            raep_types::StandardCapability::DurableRecovery,
        )],
    };
    let mut client = Client::connect(endpoint.websocket::<NorthDomain>().await?, offer, 16).await?;
    let attach = Request::Attach(AttachRequest {
        target: SessionTarget::Existing(SessionId::new(session.as_str())?),
        access: AttachAccess::Observe,
        invocation: InvocationId::generate(),
        after: None,
    });
    let id = client
        .send(Envelope::new(FrameId::generate(), 0, (), attach))
        .await?;
    let Frame::Response(reply) = client.receive().await?.ok_or("closed")?.frame else {
        return Err("expected response".into());
    };
    assert_eq!(id, reply.header.metadata.request);
    assert!(matches!(reply.message, Response::Attached(_)));
    client.shutdown().await?;
    stop.cancel();
    task.await?.map_err(std::io::Error::other)?;

    let check = PersistentMemory::open(&store_dir, None)?;
    let wm = check
        .generation_watermarks(&owner)
        .await?
        .ok_or("missing watermarks")?;
    assert_eq!(wm.unacknowledged_observations, []);
    assert_eq!(
        check
            .retire_session_generation(&owner, &session, AdmissionGeneration::new(1))
            .await?,
        1
    );
    Ok(())
}
