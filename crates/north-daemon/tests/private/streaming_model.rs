//! Scripted native SDK model for supervised streaming integration tests.

use async_trait::async_trait;
use futures_util::stream;
use norte_core::{
    ContinuityAdapter, ContinuityFragment, ContinuityScope, ContinuitySemantics, ContinuityToken,
    FinishReason, GenerationCapabilities, Message, Model, ModelRef, ModelRequest, ModelStream,
    ProviderError, ProviderErrorKind, ReplayDecision, StreamEvent, Usage, WireFamily,
};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Notify, mpsc};

struct TestContinuity;

impl ContinuityAdapter for TestContinuity {
    #[allow(
        clippy::disallowed_types,
        reason = "norte_core::ContinuityAdapter::build trait method requires serde_json::Value"
    )]
    fn build(&self, _wire: &serde_json::Value) -> norte_core::Result<ContinuityToken> {
        Err(norte_core::Error::Codec("unused".into()))
    }

    fn merge(
        &self,
        base: Option<ContinuityToken>,
        fragment: ContinuityFragment,
    ) -> norte_core::Result<ContinuityToken> {
        let mut bytes = base.map_or_else(Vec::new, |token| token.payload().to_vec());
        bytes.extend_from_slice(&fragment.bytes);
        Ok(ContinuityToken::new(
            fragment.family,
            fragment.scope,
            fragment.schema_version,
            bytes,
        ))
    }

    fn replay(&self, _: &ModelRef, _: &[Message], _: &ContinuityToken) -> ReplayDecision {
        ReplayDecision::Replay
    }
}

fn usage(input: u64, output: u64) -> Usage {
    let mut out = Usage::default();
    out.input_tokens = Some(input);
    out.output_tokens = Some(output);
    out
}

fn chan_stream(rx: mpsc::Receiver<norte_core::Result<StreamEvent>>) -> ModelStream {
    Box::pin(stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    }))
}

pub(crate) enum Script {
    CompleteWithContinuity {
        first_sent: Arc<Notify>,
        release: Arc<Notify>,
    },
    HoldAfterUsage {
        usage_sent: Arc<Notify>,
        starts: Arc<std::sync::atomic::AtomicUsize>,
    },
    FailAfterUsage,
    Burst {
        count: usize,
        sent_all: Arc<Notify>,
    },
}

pub(super) struct ScriptedModel {
    pub(super) reference: ModelRef,
    pub(super) capabilities: GenerationCapabilities,
    pub(super) script: Script,
}

#[async_trait]
impl Model for ScriptedModel {
    fn reference(&self) -> &ModelRef {
        &self.reference
    }

    fn capabilities(&self) -> &GenerationCapabilities {
        &self.capabilities
    }

    fn continuity(&self) -> &dyn ContinuityAdapter {
        &TestContinuity
    }

    async fn stream(&self, _request: ModelRequest) -> norte_core::Result<ModelStream> {
        match &self.script {
            Script::CompleteWithContinuity {
                first_sent,
                release,
            } => Ok(stream_with_continuity(
                Arc::clone(first_sent),
                Arc::clone(release),
            )),
            Script::HoldAfterUsage { usage_sent, starts } => {
                starts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(stream_hold(Arc::clone(usage_sent)))
            }
            Script::FailAfterUsage => Ok(stream_fail()),
            Script::Burst { count, sent_all } => Ok(stream_burst(*count, Arc::clone(sent_all))),
        }
    }
}

fn stream_with_continuity(first_sent: Arc<Notify>, release: Arc<Notify>) -> ModelStream {
    let (tx, rx) = mpsc::channel(8);
    tokio::spawn(async move {
        let _ = tx.send(Ok(StreamEvent::TextStart { index: 0 })).await;
        let _ = tx
            .send(Ok(StreamEvent::TextDelta {
                index: 0,
                text: "hel".into(),
            }))
            .await;
        first_sent.notify_one();
        release.notified().await;
        let _ = tx
            .send(Ok(StreamEvent::TextDelta {
                index: 0,
                text: "lo".into(),
            }))
            .await;
        if let Ok(family) = WireFamily::new("test.wire") {
            let frag = ContinuityFragment::new(
                family,
                ContinuityScope::Any,
                1,
                ContinuitySemantics::Append,
                b"tok".to_vec(),
            );
            let _ = tx
                .send(Ok(StreamEvent::Continuity {
                    index: 0,
                    fragment: frag,
                }))
                .await;
        }
        let _ = tx.send(Ok(StreamEvent::Usage(usage(11, 7)))).await;
        let _ = tx.send(Ok(StreamEvent::Finish(FinishReason::Stop))).await;
    });
    chan_stream(rx)
}

fn stream_hold(usage_sent: Arc<Notify>) -> ModelStream {
    let (tx, rx) = mpsc::channel(8);
    tokio::spawn(async move {
        let _ = tx.send(Ok(StreamEvent::TextStart { index: 0 })).await;
        let _ = tx
            .send(Ok(StreamEvent::TextDelta {
                index: 0,
                text: "partial".into(),
            }))
            .await;
        let _ = tx.send(Ok(StreamEvent::Usage(usage(13, 5)))).await;
        usage_sent.notify_one();
        tx.closed().await;
    });
    chan_stream(rx)
}

fn stream_fail() -> ModelStream {
    let mut err = ProviderError::new(ProviderErrorKind::RateLimited, "slow down");
    err.retry_after = Some(Duration::from_secs(7));
    err.transport_retries = 2;
    let items = vec![
        Ok(StreamEvent::TextStart { index: 0 }),
        Ok(StreamEvent::TextDelta {
            index: 0,
            text: "before-fail".into(),
        }),
        Ok(StreamEvent::Usage(usage(19, 3))),
        Err(norte_core::Error::provider(err)),
    ];
    Box::pin(stream::iter(items))
}

fn stream_burst(count: usize, sent_all: Arc<Notify>) -> ModelStream {
    let (tx, rx) = mpsc::channel(8);
    tokio::spawn(async move {
        let _ = tx.send(Ok(StreamEvent::TextStart { index: 0 })).await;
        for _ in 0..count {
            let _ = tx
                .send(Ok(StreamEvent::TextDelta {
                    index: 0,
                    text: "x".into(),
                }))
                .await;
        }
        let _ = tx.send(Ok(StreamEvent::Usage(usage(5, 2)))).await;
        let _ = tx.send(Ok(StreamEvent::Finish(FinishReason::Stop))).await;
        sent_all.notify_one();
    });
    chan_stream(rx)
}
