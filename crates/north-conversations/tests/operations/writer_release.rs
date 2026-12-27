//! Writer release failure and primary-error preservation oracles.

use super::support::{
    Check, Idle, TOKEN, attach_service, contract, invoke, invoke_raw, permits, registry, seed,
};
use crate::common::FakeStore;
use norte_core::{GenerationCapabilities, ModelId, ModelRef, ProviderId};
use north_conversations::contract::{
    DeleteConversationInput, MessageBoundaryWire, ReadConversationInput, ReadConversationOutput,
    RevertConversationInput, RevertConversationOutput,
};
use north_conversations::{ConversationStore, ConversationWriter, service::adapter::StoreAdapter};
use north_daemon::{RuntimeSettings, run};
use north_domain::{Domain, ErrorCode, Negotiate, NorthDomain, Response, StandardErrorCode};
use north_runtime::{Owner, PrincipalId, ScopeId};
use raep_client::Client;
use raep_net::Endpoint;
use std::{net::SocketAddr, num::NonZeroUsize, sync::Arc, time::Duration};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "one sequential protocol walk covers all writer-release failure paths and primary error preservation"
)]
async fn writer_release_failures_preserve_primary_results_and_never_leak() -> Check {
    let (fake, faults) = FakeStore::with_faults();
    let store: Arc<dyn ConversationStore<Writer = ConversationWriter>> =
        Arc::new(StoreAdapter::new(fake));
    let conversation = seed(store.as_ref())?;
    let operations = registry(Arc::clone(&store))?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let listen: SocketAddr = listener.local_addr()?;
    drop(listener);
    let endpoint = Endpoint::new(&format!("http://{listen}"), TOKEN)?;
    let settings = RuntimeSettings {
        listen,
        bearer: TOKEN.into(),
        owner: Owner::new(PrincipalId::new("owner")?, ScopeId::new("local")?),
        parallelism: NonZeroUsize::MIN,
        recovery_bound: NonZeroUsize::MIN,
    };
    let model = ModelRef::new(ProviderId::new("fixture")?, ModelId::new("idle")?);
    let stop = CancellationToken::new();
    let (ready, start) = tokio::sync::oneshot::channel();
    let server = run(
        settings,
        north_store_memory::Memory::new(),
        Idle(model, GenerationCapabilities::default()),
        [0; 32],
        north_agents::empty_registry(),
        stop.clone().cancelled_owned(),
        move |_| {
            ready
                .send(())
                .map_err(|()| "client readiness receiver closed")?;
            Ok((operations, permits))
        },
    );
    let client = async {
        let result = tokio::time::timeout(Duration::from_secs(10), async {
            start.await?;
            let offer = Negotiate {
                client: north_domain::ClientId::generate(),
                domain: NorthDomain::identity()?,
                capabilities: vec![],
            };
            let mut client =
                Client::connect(endpoint.websocket::<NorthDomain>().await?, offer, 16).await?;
            let binding = attach_service(&mut client).await?;
            let delete = contract("north.conversations.delete")?;
            let revert = contract("north.conversations.revert")?;

            let before = faults.release_calls();
            faults.fail_release(1);
            let response = invoke_raw(
                &mut client,
                &binding,
                &delete,
                DeleteConversationInput {
                    conversation: conversation.to_string(),
                    expected_content_revision: 99,
                },
            )
            .await?;
            assert!(matches!(
                response,
                Response::Rejected(ref error)
                    if error.code == ErrorCode::Standard(StandardErrorCode::Conflict)
            ));
            assert_eq!(faults.release_calls(), before.saturating_add(1));

            let before = faults.release_calls();
            faults.fail_get(1);
            faults.fail_release(1);
            let response = invoke_raw(
                &mut client,
                &binding,
                &delete,
                DeleteConversationInput {
                    conversation: conversation.to_string(),
                    expected_content_revision: 0,
                },
            )
            .await?;
            assert!(matches!(
                response,
                Response::Rejected(ref error)
                    if error.code == ErrorCode::Standard(StandardErrorCode::BackendFailure)
            ));
            assert_eq!(faults.release_calls(), before.saturating_add(1));

            let before = faults.release_calls();
            faults.hide_get(1);
            let response = invoke_raw(
                &mut client,
                &binding,
                &delete,
                DeleteConversationInput {
                    conversation: conversation.to_string(),
                    expected_content_revision: 0,
                },
            )
            .await?;
            assert!(matches!(
                response,
                Response::Rejected(ref error)
                    if error.code == ErrorCode::Standard(StandardErrorCode::NotFound)
            ));
            assert_eq!(faults.release_calls(), before.saturating_add(1));

            let read: ReadConversationOutput = invoke(
                &mut client,
                &binding,
                &contract("north.conversations.read")?,
                ReadConversationInput {
                    conversation: conversation.to_string(),
                    snapshot: None,
                    after: None,
                    limit: None,
                },
            )
            .await?;
            let first = read.entries.first().ok_or("missing first entry")?;
            let before = faults.release_calls();
            faults.fail_release(1);
            let reverted: RevertConversationOutput = invoke(
                &mut client,
                &binding,
                &revert,
                RevertConversationInput {
                    conversation: conversation.to_string(),
                    expected_content_revision: read.snapshot.content_revision,
                    segment: first.segment.clone(),
                    item: first.item.clone(),
                    boundary: MessageBoundaryWire::Before,
                },
            )
            .await?;
            assert_eq!(reverted.receipt.conversation, conversation.to_string());
            assert_eq!(faults.release_calls(), before.saturating_add(1));

            let before = faults.release_calls();
            faults.fail_release(1);
            let response = invoke_raw(
                &mut client,
                &binding,
                &revert,
                RevertConversationInput {
                    conversation: conversation.to_string(),
                    expected_content_revision: read.snapshot.content_revision,
                    segment: first.segment.clone(),
                    item: first.item.clone(),
                    boundary: MessageBoundaryWire::Before,
                },
            )
            .await?;
            assert!(matches!(
                response,
                Response::Rejected(ref error)
                    if error.code == ErrorCode::Standard(StandardErrorCode::Conflict)
            ));
            assert_eq!(faults.release_calls(), before.saturating_add(1));
            client.shutdown().await?;
            Ok::<(), Box<dyn std::error::Error>>(())
        })
        .await;
        stop.cancel();
        result
    };
    let joined = Box::pin(async { tokio::join!(server, client) });
    let (server, client) = tokio::time::timeout(Duration::from_secs(20), joined).await?;
    server?;
    client??;
    Ok(())
}
