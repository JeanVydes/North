//! Real loopback WebSocket E2E tests for finalized blob release and cross-session isolation.
#![cfg(target_os = "linux")]

use async_trait::async_trait;
use futures_util::stream;
use norte_core::{
    BlobId, ContinuityAdapter, FinishReason, GenerationCapabilities, MediaKind, MediaPart,
    MediaSource, Message, MimeType, Modality, ModalityLimits, Model, ModelId, ModelRef,
    ModelRequest, ModelStream, Part, ProviderId, Role, StreamEvent, TextPart,
    no_continuity::NoContinuity,
};
use north_client::{
    ClientConfig, DeliveryItem, NorthClient, SubmissionRequest, SystemClock,
    transports::native::NativeTransport,
};
use north_daemon::{RuntimeSettings, run};
use north_domain::{
    AdvertisedCapability, Event, NorthDomain, NorthSessionTarget, StandardCapability, TransferChunk,
};
use north_operation_api::{OperationRegistry, ScopeCheck};
use north_runtime::{Owner, PrincipalId, ScopeId};
use north_store_memory::Memory;
use raep_net::NetworkCarrier;
use std::error::Error;
use std::num::NonZeroUsize;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn Error>>;
const TOKEN: &str = "north-artifact-lifecycle-e2e-token-01";

#[derive(Clone)]
struct OkModel {
    reference: ModelRef,
    caps: GenerationCapabilities,
}

#[async_trait]
impl Model for OkModel {
    fn reference(&self) -> &ModelRef {
        &self.reference
    }
    fn capabilities(&self) -> &GenerationCapabilities {
        &self.caps
    }
    fn continuity(&self) -> &dyn ContinuityAdapter {
        &NoContinuity
    }
    async fn stream(&self, request: ModelRequest) -> norte_core::Result<ModelStream> {
        for msg in &request.messages {
            for part in &msg.parts {
                if let Part::Media(media) = part
                    && !matches!(media.source, MediaSource::Inline(_))
                {
                    return Err(norte_core::Error::InvalidInput("unresolved blob".into()));
                }
            }
        }
        Ok(Box::pin(stream::iter([
            Ok(StreamEvent::TextStart { index: 0 }),
            Ok(StreamEvent::TextDelta {
                index: 0,
                text: "ok".to_owned(),
            }),
            Ok(StreamEvent::Finish(FinishReason::Stop)),
        ])))
    }
}

fn pdf_message(bytes: &[u8]) -> Check<Message> {
    Ok(Message::new(
        Role::User,
        vec![
            Part::Text(TextPart::new("check")),
            Part::Media(MediaPart::new(
                MediaKind::Document,
                MediaSource::Blob(BlobId::of(bytes)),
                MimeType::new("application/pdf")?,
            )),
        ],
    ))
}

async fn connect_ready(
    transport: &NativeTransport,
) -> Check<NorthClient<NetworkCarrier<NorthDomain>, SystemClock>> {
    let config = ClientConfig::default().offer(AdvertisedCapability::Known(
        StandardCapability::ContentTransfer,
    ));
    for _ in 0..50 {
        if let Ok(client) = NorthClient::connect_with(transport, config.clone(), SystemClock).await
        {
            return Ok(client);
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    Err("daemon did not become ready".into())
}

#[tokio::test]
async fn release_artifact_enforces_dedup_cross_session_denial_and_reclaims_quota() -> Check {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    drop(listener);
    let doc_limits = ModalityLimits::builder()
        .mime_type(MimeType::new("application/pdf")?)
        .max_bytes(1024 * 1024)
        .max_count(4)
        .build()?;
    let model = OkModel {
        reference: ModelRef::new(ProviderId::new("test")?, ModelId::new("doc")?),
        caps: GenerationCapabilities::builder()
            .input(Modality::Text)
            .output(Modality::Text)
            .input_limits(Modality::Document, doc_limits)
            .build()?,
    };
    let stop = CancellationToken::new();
    let settings = RuntimeSettings {
        listen: addr,
        bearer: TOKEN.to_owned(),
        owner: Owner::new(PrincipalId::new("owner")?, ScopeId::new("local")?),
        parallelism: NonZeroUsize::MIN,
        recovery_bound: NonZeroUsize::MIN,
    };
    let shutdown = stop.clone();
    let task = tokio::spawn(async move {
        run(
            settings,
            Memory::new(),
            model,
            [7; 32],
            north_agents::empty_registry(),
            shutdown.cancelled_owned(),
            |_| Ok((OperationRegistry::new(0, 0, 0), |_: &ScopeCheck| false)),
        )
        .await
        .map_err(|err| err.to_string())
    });

    let transport = NativeTransport::websocket(&format!("http://{addr}"), TOKEN)?;
    let mut client_a = connect_ready(&transport).await?;
    let mut client_b = connect_ready(&transport).await?;
    let _sess_a = client_a.create_session(NorthSessionTarget::Service).await?;
    let sess_b = client_b.create_session(NorthSessionTarget::Service).await?;

    // Repeated upload + release cycles exceed the default per-session blob cap (32).
    for i in 0..36_u8 {
        let payload = format!("%PDF-1.7\ncycle-{i}\n%%EOF\n").into_bytes();
        let id = client_a.upload_artifact(&payload).await?;
        client_a.release_artifact(id).await?;
    }

    // Both sessions upload identical bytes; A cannot release B's handle.
    let shared = b"%PDF-1.7\nshared-e2e-doc\n%%EOF\n".to_vec();
    let shared_id = client_a.upload_artifact(&shared).await?;
    assert_eq!(client_b.upload_artifact(&shared).await?, shared_id);
    let forged_ref = shared_id.to_release_resource_ref(&sess_b.session)?;
    assert!(
        client_a
            .send_transfer_chunk(forged_ref, 0, TransferChunk::Abort)
            .await
            .is_err()
    );

    // Releasing A's copy denies A's submit while leaving B's copy usable!
    client_a.release_artifact(shared_id).await?;
    assert!(
        client_a
            .submit(SubmissionRequest::new(pdf_message(&shared)?))
            .await
            .is_err()
    );
    let exec = client_b
        .submit(SubmissionRequest::new(pdf_message(&shared)?))
        .await?;
    while let Some(DeliveryItem::Event(ev)) = client_b.next_delivery().await? {
        let done = matches!(
            &ev.envelope.message,
            Event::Execution(p) if p.execution_id == exec && p.observation.is_terminal()
        );
        client_b.confirm(ev.confirm)?;
        if done {
            let _ = client_b.acknowledge().await?;
            break;
        }
    }

    client_a.close_session().await?;
    client_b.close_session().await?;
    stop.cancel();
    task.await??;
    Ok(())
}
