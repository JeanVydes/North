//! Operation facts and the guarantees the selected adapter actually provides.

use super::super::super::{
    Adapter, ProviderError,
    evidence::{EvidenceError, known},
};
use super::super::Negatives;
use icr::records::OperationFact;
use norte::{
    CacheMechanism, Feature, GenerationCapabilitiesBuilder, GenerationSupportBuilder,
    SupportedParam,
};

#[allow(
    clippy::match_same_arms,
    reason = "accepted continuations and ignored facts are both no-ops but must stay distinct from rejection"
)]
pub(super) fn apply_facts(
    mut caps: GenerationCapabilitiesBuilder,
    mut params: GenerationSupportBuilder,
    mut reasoning: norte::ReasoningBuilder,
    negatives: &mut Negatives,
    generation: &icr::records::GenerationContract,
    facts: &std::collections::BTreeMap<String, icr::knowledge::Knowledge<OperationFact>>,
    adapter: Adapter,
) -> Result<
    (
        GenerationCapabilitiesBuilder,
        GenerationSupportBuilder,
        norte::ReasoningBuilder,
    ),
    ProviderError,
> {
    for assertion in facts.values() {
        let Some(fact) = known(assertion)? else {
            continue;
        };
        if apply_feature_fact(fact, &mut caps, &mut params, &mut reasoning, negatives) {
            continue;
        }
        match fact {
            OperationFact::ReasoningEfforts { levels } => {
                reasoning = reasoning.supported(true).efforts(levels.iter().copied());
                params = params.supported(SupportedParam::ReasoningEffort);
            }
            OperationFact::MinOutputTokens { min } => {
                // Materialized in the SDK descriptor, which validates it against
                // the ceiling and rejects explicit allowances below it. A ceiling
                // established below the minimum is contradictory evidence.
                if let Some(limit) = known(&generation.limits.max_output_tokens)?
                    && limit.get() < min.get()
                {
                    return Err(EvidenceError::Disputed.into());
                }
                caps = caps.min_output(min.get());
            }
            // Ignored deliberately, and nothing is granted by ignoring it, by owner:
            // - other operations, resources or modalities with their own contracts
            //   (batch, embeddings, decisions, file services, retention);
            // - no executable field exists in this SDK revision, so the adapter's
            //   wire contract remains the enforcement point (default effort,
            //   thinking threshold, token bounds beyond the context ceiling,
            //   schema placement, cache key order);
            // - the remaining feature flags describe request policies (cache keys,
            //   file downloads, refusal shape) that no capability field owns.
            // Facts with executable consequences that this composition cannot prove
            // are rejected when established (not silently ignored).
            // Incompatible parameters are only accepted when the native contract
            // makes the combination unrepresentable. Responses continuation is a
            // typed enum (PreviousResponseId | Conversation), so this pair cannot
            // be expressed. Other incompatibilities are rejected explicitly.
            OperationFact::Incompatible { left, right }
                if incompatible_guaranteed(adapter, *left, *right) => {}
            OperationFact::Continuation { strategy }
                if continuation_guaranteed(adapter, *strategy) => {}
            // Remaining executable facts: reject explicitly when this composition
            // cannot prove semantic compliance (no silent ignore, no universal engine).
            OperationFact::Incompatible { .. }
            | OperationFact::PriorThinking { .. }
            | OperationFact::FunctionRequirement { .. }
            | OperationFact::Continuation { .. }
            | OperationFact::SignatureReplay { .. } => {
                return Err(EvidenceError::Unsupported.into());
            }
            OperationFact::BatchOutputTokens { .. }
            | OperationFact::EmbeddingDimensions { .. }
            | OperationFact::EmbeddingInputs { .. }
            | OperationFact::DecisionQuestions { .. }
            | OperationFact::DecisionOptions { .. }
            | OperationFact::DecisionKinds { .. }
            | OperationFact::DecisionImages { .. }
            | OperationFact::FileLimits { .. }
            | OperationFact::PreviewFileLimits { .. }
            | OperationFact::InputTokens { .. }
            | OperationFact::ContextTokens { .. }
            | OperationFact::SegmentTokens { .. }
            | OperationFact::DefaultEffort { .. }
            | OperationFact::ThinkingPolicy { .. }
            | OperationFact::StreamUsage { .. }
            | OperationFact::SchemaPlacement { .. }
            | OperationFact::CacheKeyOrder { .. }
            | OperationFact::PromptCache { .. }
            | OperationFact::CacheWrites { .. }
            | OperationFact::RetentionDays { .. }
            | OperationFact::Feature { .. } => {}
        }
    }
    Ok((caps, params, reasoning))
}

/// Whether the selected adapter makes the pair unrepresentable on its own
/// contract. Responses models continuation as one typed enum, so the two
/// variants cannot coexist there; chat has neither parameter.
fn incompatible_guaranteed(
    adapter: Adapter,
    left: icr::records::Parameter,
    right: icr::records::Parameter,
) -> bool {
    use icr::records::Parameter::{Conversation, PreviousResponseId};
    matches!(adapter, Adapter::Responses)
        && matches!(
            (left, right),
            (PreviousResponseId, Conversation) | (Conversation, PreviousResponseId)
        )
}

/// Continuation strategies the executed adapter path can actually uphold.
///
/// Both adapters send the full message list on the `stream` path this host
/// executes, which is the `FullMessages` shape. A stored response id is a typed
/// Responses continuation that chat does not have. Encrypted stateless items
/// are not represented by either adapter contract, so their presence elsewhere
/// in the SDK proves nothing.
fn continuation_guaranteed(adapter: Adapter, strategy: icr::records::Strategy) -> bool {
    use icr::records::Strategy;
    match (adapter, strategy) {
        // Both adapters send the full message list on the executed path.
        (_, Strategy::FullMessages) => true,
        // Responses expresses prior turns and encrypted reasoning items as
        // input items; chat has no equivalent representation.
        (Adapter::Responses, Strategy::StoredResponseId | Strategy::StatelessEncryptedItems) => {
            true
        }
        (Adapter::Chat, Strategy::StoredResponseId | Strategy::StatelessEncryptedItems) => false,
        // Strategies with no demonstrated executable mechanism are rejected
        // when a contract requires them, never silently ignored.
        _ => false,
    }
}

/// false for facts this helper does not own.
fn apply_feature_fact(
    fact: &OperationFact,
    caps: &mut GenerationCapabilitiesBuilder,
    params: &mut GenerationSupportBuilder,
    reasoning: &mut norte::ReasoningBuilder,
    negatives: &mut Negatives,
) -> bool {
    match fact {
        OperationFact::Feature {
            feature: icr::records::Feature::ReasoningDisabled,
            supported,
        } => {
            if *supported {
                *reasoning = std::mem::take(reasoning).supported(true).can_disable(true);
                *params = std::mem::take(params).supported(SupportedParam::Reasoning);
            } else {
                negatives.can_disable = true;
            }
            true
        }
        OperationFact::Feature {
            feature: icr::records::Feature::ForcedToolChoice,
            supported: true,
        } => {
            *caps = std::mem::take(caps).feature(Feature::ForcedToolChoice);
            true
        }
        OperationFact::Feature {
            feature: icr::records::Feature::ForcedToolChoice,
            supported: false,
        } => {
            negatives.features.insert(Feature::ForcedToolChoice);
            true
        }
        OperationFact::Feature {
            feature: icr::records::Feature::ImplicitCache,
            supported: true,
        }
        | OperationFact::PromptCache { .. } => {
            *caps = std::mem::take(caps).cache_mechanism(CacheMechanism::Automatic);
            true
        }
        OperationFact::Feature {
            feature: icr::records::Feature::ImplicitCache,
            supported: false,
        } => {
            negatives.cache.insert(CacheMechanism::Automatic);
            true
        }
        OperationFact::Feature {
            feature: icr::records::Feature::ExplicitCache,
            supported: true,
        } => {
            *caps = std::mem::take(caps).cache_mechanism(CacheMechanism::Explicit);
            true
        }
        OperationFact::Feature {
            feature: icr::records::Feature::ExplicitCache,
            supported: false,
        } => {
            negatives.cache.insert(CacheMechanism::Explicit);
            true
        }
        OperationFact::CacheWrites {
            automatic,
            explicit,
            ..
        } => {
            if *automatic {
                *caps = std::mem::take(caps).cache_mechanism(CacheMechanism::Automatic);
            } else {
                negatives.cache.insert(CacheMechanism::Automatic);
            }
            if *explicit {
                *caps = std::mem::take(caps).cache_mechanism(CacheMechanism::Explicit);
            } else {
                negatives.cache.insert(CacheMechanism::Explicit);
            }
            true
        }
        OperationFact::DefaultEffort { level } => {
            *reasoning = std::mem::take(reasoning)
                .supported(true)
                .default_effort(*level);
            *params = std::mem::take(params).supported(SupportedParam::ReasoningEffort);
            true
        }
        _ => false,
    }
}
