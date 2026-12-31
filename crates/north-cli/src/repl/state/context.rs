//! Context token budget state surfaced in the REPL footer.

/// Accuracy classification mirroring `north.agent-loop.execute@0.3.0`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BudgetConfidenceView {
    /// Directly backed by provider usage.
    Exact,
    /// Estimated from encoded message size.
    Estimated,
    /// Limit unavailable or not yet reported.
    #[default]
    Unavailable,
}

impl BudgetConfidenceView {
    /// Short badge text for footer display.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Estimated => "est",
            Self::Unavailable => "n/a",
        }
    }
}

/// Latest context budget snapshot emitted by `ContextBudgetUpdated`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextBudgetState {
    /// Tokens currently used in the active projection.
    pub used_tokens: u64,
    /// Model/host ceiling in tokens, when known.
    pub limit_tokens: Option<u64>,
    /// Remaining tokens before the ceiling, when known.
    pub remaining_tokens: Option<u64>,
    /// Percentage used (`0..=100`), when known.
    pub percent_used: Option<u8>,
    /// Confidence classification.
    pub confidence: BudgetConfidenceView,
    /// Origin event (`"resolution"`, `"usage"`, `"compaction"`, etc.).
    pub source: String,
}

impl ContextBudgetState {
    /// Updates state from a `ContextBudgetUpdated` observation.
    pub fn apply(
        &mut self,
        used_tokens: u64,
        limit_tokens: Option<u64>,
        remaining_tokens: Option<u64>,
        percent_used: Option<u8>,
        confidence: BudgetConfidenceView,
        source: String,
    ) {
        self.used_tokens = used_tokens;
        self.limit_tokens = limit_tokens;
        self.remaining_tokens = remaining_tokens;
        self.percent_used = percent_used;
        self.confidence = confidence;
        self.source = source;
    }

    /// Seeds the known model context ceiling from the catalog before the first
    /// host `ContextBudgetUpdated` observation arrives.
    pub fn seed_limit(&mut self, limit: u64) {
        if limit == 0 {
            return;
        }
        self.limit_tokens = Some(limit);
        let used = self.used_tokens;
        self.remaining_tokens = Some(limit.saturating_sub(used));
        let pct = u128::from(used)
            .saturating_mul(100)
            .checked_div(u128::from(limit))
            .unwrap_or(0);
        self.percent_used = Some(u8::try_from(pct.min(100)).unwrap_or(100));
        if self.confidence == BudgetConfidenceView::Unavailable {
            self.confidence = BudgetConfidenceView::Estimated;
        }
    }

    /// Fraction in `0.0..=1.0` suitable for `terminalui::components::gauge::Gauge`.
    #[must_use]
    pub fn ratio(&self) -> f64 {
        if let Some(pct) = self.percent_used {
            return f64::from(pct.min(100)) / 100.0;
        }
        match self.limit_tokens {
            Some(limit) if limit > 0 => {
                let used = self.used_tokens.min(limit);
                let pct = used.saturating_mul(100).checked_div(limit).unwrap_or(0);
                f64::from(u8::try_from(pct.min(100)).unwrap_or(100)) / 100.0
            }
            _ => 0.0,
        }
    }
}
