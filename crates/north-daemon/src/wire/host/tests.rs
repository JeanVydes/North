//! A durable receipt lookup must reproduce exactly one runtime commitment.
use super::{Host, OperationGate, submission};
use norte_core::{
    ContinuityAdapter, GenerationCapabilities, Model, ModelRef, ModelRequest, ModelStream,
    no_continuity::NoContinuity,
};
use north_runtime::{Owner, PrincipalId, ScopeId, supervisor::Supervisor};
use raep_core::{Fingerprint, OperationKey};
use raep_ports::{ExecutionControl, InvocationContext, RuntimeError, SessionAccess};
use raep_types::{
    CapabilitySet, Content, ContentPart, InvocationId, Message, MessageId, ResourceRef,
};
use std::{num::NonZeroUsize, sync::Arc, time::Duration};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

struct Peer {
    model: ModelRef,
    capabilities: GenerationCapabilities,
    polled: Notify,
    calls: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl Model for Peer {
    fn reference(&self) -> &ModelRef {
        &self.model
    }
    fn capabilities(&self) -> &GenerationCapabilities {
        &self.capabilities
    }
    fn continuity(&self) -> &dyn ContinuityAdapter {
        &NoContinuity
    }
    async fn stream(&self, _: ModelRequest) -> norte_core::Result<ModelStream> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.polled.notify_one();
        Ok(Box::pin(futures_util::stream::iter([Ok(
            norte_core::StreamEvent::Finish(norte_core::FinishReason::Length),
        )])))
    }
}

#[tokio::test]
async fn reconciliation_checks_exact_binding_without_dispatch()
-> Result<(), Box<dyn std::error::Error>> {
    let owner = Owner::new(PrincipalId::new("owner")?, ScopeId::new("local")?);
    let stop = CancellationToken::new();
    let cap = NonZeroUsize::MIN;
    let (supervisor, worker) = Supervisor::start(
        north_store_memory::Memory::new(),
        &owner,
        cap,
        cap,
        stop.clone(),
    )
    .await?;
    let peer = Arc::new(Peer {
        model: "fixture/model".parse()?,
        capabilities: GenerationCapabilities::default(),
        polled: Notify::new(),
        calls: std::sync::atomic::AtomicUsize::new(0),
    });
    let gate = Arc::new(OperationGate::default());
    let first = Host::new(
        owner.clone(),
        supervisor.clone(),
        peer.clone(),
        [1; 32],
        gate.clone(),
    )?;
    let changed = Host::new(
        owner.clone(),
        supervisor.clone(),
        peer.clone(),
        [2; 32],
        gate,
    )?;
    let invocation = |resource| {
        InvocationContext::new(
            OperationKey::new(first.principal.clone(), resource, InvocationId::generate()),
            Fingerprint::new([1; 32]),
            CapabilitySet::new(),
        )
    };
    let create = invocation(ResourceRef::Agent(first.agent.clone()));
    let session = first.create(&create, &first.agent).await?;
    let request = invocation(ResourceRef::Session(session.clone()));
    let fresh = Message {
        id: MessageId::generate(),
        content: Content::new(vec![ContentPart::Text("fixture".into())])?,
    };
    assert!(matches!(
        first.reconcile_submission(&request, &session).await,
        Err(RuntimeError::OutcomeUnknown { .. })
    ));
    let execution = first.submit(&request, &session, fresh.clone()).await?;
    tokio::time::timeout(Duration::from_secs(5), peer.polled.notified()).await?;
    let original = submission(&request, &session, &[1; 32])?;
    let different = submission(&request, &session, &[2; 32])?;
    assert_eq!(original.key(), different.key());
    assert!(matches!(
        supervisor.observations().receipt(&owner, &original).await,
        Err(north_runtime::supervisor::SupervisionError::Conflict)
    ));
    assert_eq!(
        first.reconcile_submission(&request, &session).await?,
        execution
    );
    assert!(matches!(
        changed.reconcile_submission(&request, &session).await,
        Err(RuntimeError::Conflict { .. })
    ));
    assert!(matches!(
        changed.submit(&request, &session, fresh).await,
        Err(RuntimeError::Conflict { .. })
    ));
    assert_eq!(
        first.reconcile_submission(&request, &session).await?,
        execution
    );
    stop.cancel();
    worker.await??;
    assert_eq!(peer.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    Ok(())
}
