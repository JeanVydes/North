//! Shared fixture model and statistics helpers for `bench_block5`.
use std::num::NonZeroUsize;

use norte_core::{
    ContinuityAdapter, FinishReason, GenerationCapabilities, Model, ModelRef, ModelRequest,
    ModelStream, StreamEvent, no_continuity::NoContinuity,
};

pub struct FastModel(pub ModelRef, pub GenerationCapabilities);

#[async_trait::async_trait]
impl Model for FastModel {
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
        Ok(Box::pin(futures_util::stream::iter(vec![
            Ok(StreamEvent::TextDelta {
                index: 0,
                text: "ok".to_owned(),
            }),
            Ok(StreamEvent::Finish(FinishReason::Stop)),
        ])))
    }
}

pub fn nz(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).unwrap_or(NonZeroUsize::MIN)
}

pub fn vm_rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                l.strip_prefix("VmRSS:")?
                    .split_whitespace()
                    .next()?
                    .parse()
                    .ok()
            })
        })
        .unwrap_or(0)
}

pub fn stats(name: &str, mut samples_us: Vec<u128>, cold_us: u128) {
    samples_us.sort_unstable();
    let n = samples_us.len();
    let idx = |pct: usize| {
        n.saturating_mul(pct)
            .div_ceil(100)
            .saturating_sub(1)
            .min(n.saturating_sub(1))
    };
    let (p50, p95, p99) = (
        samples_us.get(idx(50)).copied().unwrap_or(0),
        samples_us.get(idx(95)).copied().unwrap_or(0),
        samples_us.get(idx(99)).copied().unwrap_or(0),
    );
    let total_us: u128 = samples_us.iter().sum();
    let ops_per_s = u128::try_from(n)
        .unwrap_or(0)
        .saturating_mul(1_000_000)
        .checked_div(total_us)
        .unwrap_or(0);
    println!(
        "BENCH name={name} samples={n} cold_us={cold_us} p50_us={p50} p95_us={p95} p99_us={p99} ops_per_s={ops_per_s} rss_kib={}",
        vm_rss_kib()
    );
}
