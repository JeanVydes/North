//! Functional checks of supervised streaming inference, partial usage recovery,
//! typed provider error inspection, gap reporting, and revocation denial.
#![cfg(target_os = "linux")]

#[allow(
    dead_code,
    unused_imports,
    reason = "integration test compiles production inference services module directly"
)]
#[path = "../src/inference/mod.rs"]
mod inference;

#[path = "private/streaming_harness.rs"]
mod harness;

use harness::{DEADLINE, Harness, R, Script};
use norte_core::{Part, ProviderErrorKind, StreamEvent};
use north_inference_api::InferenceError;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

#[tokio::test]
async fn streaming_partial_recovery_gaps_and_revocation() -> R {
    check_live_and_continuity().await?;
    check_cancel_and_provider_error().await?;
    check_gap_and_revocation().await
}

async fn check_live_and_continuity() -> R {
    let first_sent = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let live = Harness::start(Script::CompleteWithContinuity {
        first_sent: Arc::clone(&first_sent),
        release: Arc::clone(&release),
    })
    .await?;
    let mut stream = live.service.infer_stream(live.request()).await?;
    assert_ne!(stream.execution().as_str(), "");
    first_sent.notified().await;
    assert!(matches!(
        tokio::time::timeout(DEADLINE, stream.next_event()).await?,
        Some(StreamEvent::TextStart { index: 0 })
    ));
    assert!(matches!(
        tokio::time::timeout(DEADLINE, stream.next_event()).await?,
        Some(StreamEvent::TextDelta { ref text, .. }) if text == "hel"
    ));
    release.notify_one();
    while stream.next_event().await.is_some() {}
    assert!(!stream.had_event_gap());
    let done = stream
        .finish()
        .await
        .map_err(|f| format!("unexpected failure: {:?}", f.error))?;
    assert_eq!(done.accumulated.usage.input_tokens, Some(11));
    assert_eq!(done.accumulated.usage.output_tokens, Some(7));
    assert!(done.continuity?.is_some());
    live.shutdown().await
}

async fn check_cancel_and_provider_error() -> R {
    let usage_sent = Arc::new(Notify::new());
    let starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let cancel = Harness::start(Script::HoldAfterUsage {
        usage_sent: Arc::clone(&usage_sent),
        starts: Arc::clone(&starts),
    })
    .await?;
    // On the current-thread runtime the dispatcher cannot run between
    // submitting the command and abandoning its pending receipt.
    let mut admission = cancel.service.infer_stream(cancel.request());
    assert!(
        std::future::poll_fn(|cx| std::task::Poll::Ready(admission.as_mut().poll(cx).is_pending()))
            .await
    );
    drop(admission);
    let mut stream = cancel.service.infer_stream(cancel.request()).await?;
    tokio::time::timeout(DEADLINE, usage_sent.notified()).await?;
    for _ in 0..3 {
        let _ = tokio::time::timeout(DEADLINE, stream.next_event()).await?;
    }
    stream.cancel();
    let failed = stream
        .finish()
        .await
        .err()
        .ok_or("expected cancelled failure")?;
    assert!(matches!(failed.error, InferenceError::Cancelled));
    let partial = failed.partial.ok_or("expected partial usage on cancel")?;
    assert_eq!(partial.usage.input_tokens, Some(13));
    assert_eq!(partial.usage.output_tokens, Some(5));
    cancel.shutdown().await?;
    assert_eq!(starts.load(std::sync::atomic::Ordering::SeqCst), 1);

    let err_h = Harness::start(Script::FailAfterUsage).await?;
    let stream = err_h.service.infer_stream(err_h.request()).await?;
    let failed = stream
        .finish()
        .await
        .err()
        .ok_or("expected provider failure")?;
    let provider = failed
        .error
        .provider_error()
        .ok_or("expected typed ProviderError")?;
    assert_eq!(provider.kind, ProviderErrorKind::RateLimited);
    assert_eq!(provider.retry_after, Some(Duration::from_secs(7)));
    assert_eq!(provider.transport_retries, 2);
    let partial = failed
        .partial
        .ok_or("expected partial usage on provider failure")?;
    assert_eq!(partial.usage.input_tokens, Some(19));
    assert_eq!(partial.usage.output_tokens, Some(3));
    err_h.shutdown().await
}

async fn check_gap_and_revocation() -> R {
    let sent_all = Arc::new(Notify::new());
    let burst = Harness::start(Script::Burst {
        count: 120,
        sent_all: Arc::clone(&sent_all),
    })
    .await?;
    let stream = burst.service.infer_stream(burst.request()).await?;
    tokio::time::timeout(DEADLINE, sent_all.notified()).await?;
    assert!(stream.had_event_gap());
    let done = stream
        .finish()
        .await
        .map_err(|f| format!("burst failed: {:?}", f.error))?;
    assert_eq!(done.accumulated.usage.input_tokens, Some(5));
    let text_len = done.accumulated.parts.iter().find_map(|p| match p {
        Part::Text(t) => Some(t.text.len()),
        _ => None,
    });
    assert_eq!(text_len, Some(120));
    burst.shutdown().await?;

    let usage_sent = Arc::new(Notify::new());
    let rev = Harness::start(Script::HoldAfterUsage {
        usage_sent: Arc::clone(&usage_sent),
        starts: Arc::default(),
    })
    .await?;
    let mut stream = rev.service.infer_stream(rev.request()).await?;
    tokio::time::timeout(DEADLINE, usage_sent.notified()).await?;
    // Read only 1 of the 3 already-buffered events so at least 2 remain queued
    // in the channel when revocation fires.
    let _ = tokio::time::timeout(DEADLINE, stream.next_event()).await?;
    rev.revoked.cancel();
    assert!(
        tokio::time::timeout(DEADLINE, stream.next_event())
            .await?
            .is_none(),
        "previously buffered stream events must not be disclosed after revocation"
    );
    let failed = stream
        .finish()
        .await
        .err()
        .ok_or("expected revocation failure")?;
    assert!(matches!(failed.error, InferenceError::Unauthorized));
    assert!(failed.partial.is_none());
    rev.shutdown().await?;

    let non_stream_sent = Arc::new(Notify::new());
    let non_stream = Harness::start(Script::HoldAfterUsage {
        usage_sent: Arc::clone(&non_stream_sent),
        starts: Arc::default(),
    })
    .await?;
    let request = non_stream.request();
    let service = Arc::clone(&non_stream.service);
    let call = tokio::spawn(async move { service.infer(request).await });
    tokio::time::timeout(DEADLINE, non_stream_sent.notified()).await?;
    non_stream.revoked.cancel();
    let result = tokio::time::timeout(DEADLINE, call).await??;
    assert!(matches!(result, Err(InferenceError::Unauthorized)));
    non_stream.shutdown().await
}
