//! Real loopback E2E test for RAEP `ContentTransfer`, abort, and `MediaSource::Blob` resolution.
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
    AdvertisedCapability, ArtifactId, Event, NorthDomain, NorthSessionTarget, StandardCapability,
};
use north_operation_api::{OperationRegistry, ScopeCheck};
use north_runtime::{Owner, PrincipalId, ScopeId};
use north_store_memory::Memory;
use raep_net::NetworkCarrier;
use std::error::Error;
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn Error>>;
const TOKEN: &str = "north-artifact-transfer-e2e-token-0001";

#[derive(Clone)]
struct CaptureModel {
    reference: ModelRef,
    caps: GenerationCapabilities,
    seen: Arc<Mutex<Vec<Vec<u8>>>>,
}

#[async_trait]
impl Model for CaptureModel {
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
        let mut captured = Vec::new();
        for msg in &request.messages {
            for part in &msg.parts {
                if let Part::Media(media) = part {
                    match &media.source {
                        MediaSource::Inline(bytes) => captured.push(bytes.clone()),
                        other => {
                            return Err(norte_core::Error::InvalidInput(format!(
                                "expected resolved inline media, got {other:?}"
                            )));
                        }
                    }
                }
            }
        }
        if let Ok(mut guard) = self.seen.lock() {
            guard.extend(captured);
        }
        let ok = stream::iter([
            Ok(StreamEvent::TextStart { index: 0 }),
            Ok(StreamEvent::TextDelta {
                index: 0,
                text: "ok".to_owned(),
            }),
            Ok(StreamEvent::Finish(FinishReason::Stop)),
        ]);
        Ok(Box::pin(ok))
    }
}

fn multimodal_caps() -> Check<GenerationCapabilities> {
    let img_limits = ModalityLimits::builder()
        .mime_type(MimeType::new("image/png")?)
        .max_bytes(1024 * 1024)
        .max_count(4)
        .build()?;
    let doc_limits = ModalityLimits::builder()
        .mime_type(MimeType::new("application/pdf")?)
        .max_bytes(1024 * 1024)
        .max_count(4)
        .build()?;
    Ok(GenerationCapabilities::builder()
        .input(Modality::Text)
        .output(Modality::Text)
        .input_limits(Modality::Image, img_limits)
        .input_limits(Modality::Document, doc_limits)
        .build()?)
}

#[tokio::test]
async fn chunked_transfer_abort_and_blob_resolution_work_end_to_end() -> Check {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    drop(listener);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let model = CaptureModel {
        reference: ModelRef::new(ProviderId::new("test")?, ModelId::new("vision")?),
        caps: multimodal_caps()?,
        seen: Arc::clone(&seen),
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
            [9; 32],
            north_agents::empty_registry(),
            shutdown.cancelled_owned(),
            |_| Ok((OperationRegistry::new(0, 0, 0), |_: &ScopeCheck| false)),
        )
        .await
        .map_err(|err| err.to_string())
    });

    let origin = format!("http://{addr}");
    let transport = NativeTransport::websocket(&origin, TOKEN)?;
    let mut client = connect_ready(&transport).await?;
    client.create_session(NorthSessionTarget::Service).await?;

    let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    png.extend(std::iter::repeat_n(0x42_u8, 40_000));
    let pdf = b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n%%EOF\n".to_vec();

    // Begin + abort releases staging so a subsequent finish is rejected.
    let partial = client.begin_transfer(&png[..32]).await?;
    client.abort_transfer(&partial, 32).await?;
    assert!(client.finish_transfer(&partial, 32).await.is_err());

    // Upload real PNG across multiple chunks and PDF in one chunk.
    let png_id = client.upload_artifact(&png).await?;
    let pdf_id = client.upload_artifact(&pdf).await?;
    assert_eq!(png_id, ArtifactId::of(&png));
    assert_eq!(pdf_id, ArtifactId::of(&pdf));

    // Submit message referencing MediaSource::Blob for both PNG and PDF.
    let message = Message::new(
        Role::User,
        vec![
            Part::Text(TextPart::new("inspect both")),
            Part::Media(MediaPart::new(
                MediaKind::Image,
                MediaSource::Blob(BlobId::of(&png)),
                MimeType::new("image/png")?,
            )),
            Part::Media(MediaPart::new(
                MediaKind::Document,
                MediaSource::Blob(BlobId::of(&pdf)),
                MimeType::new("application/pdf")?,
            )),
        ],
    );
    let exec = client.submit(SubmissionRequest::new(message)).await?;
    while let Some(DeliveryItem::Event(ev)) = client.next_delivery().await? {
        let done = matches!(
            &ev.envelope.message,
            Event::Execution(p) if p.execution_id == exec && p.observation.is_terminal()
        );
        client.confirm(ev.confirm)?;
        if done {
            let _ = client.acknowledge().await?;
            break;
        }
    }

    let got = seen.lock().map_err(|_| "poison")?.clone();
    assert_eq!(got, vec![png.clone(), pdf.clone()]);
    client.close_session().await?;
    stop.cancel();
    task.await??;
    Ok(())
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
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    Err("daemon did not become ready".into())
}
