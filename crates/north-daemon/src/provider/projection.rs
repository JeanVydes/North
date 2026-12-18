//! Project confirmed generation facts onto the existing executable SDK types.

use super::{
    ProviderError,
    evidence::{EvidenceError, known},
    wire::Adapter,
};
use icr::{
    ResolvedContract,
    knowledge::Applicability,
    records::{OperationFact, OutputSupport, effective_for, quirk_category},
};
use jiff::Timestamp;
use norte::{
    CacheMechanism, Feature, GenerationCapabilities, GenerationCapabilitiesBuilder,
    GenerationSupport, GenerationSupportBuilder, Modality, Reasoning, SupportedParam, ToolKind,
    http::{Quirk, Quirks},
};

/// Established negatives: properties the evidence affirmatively refuses.
/// They are knowledge, distinct from absence, and an operator declaration
/// may not claim them.
#[derive(Default)]
pub(super) struct Negatives {
    pub(super) tool_kinds: std::collections::BTreeSet<ToolKind>,
    pub(super) features: std::collections::BTreeSet<Feature>,
    pub(super) structured: std::collections::BTreeSet<norte::StructuredOutputMode>,
    pub(super) cache: std::collections::BTreeSet<CacheMechanism>,
    pub(super) params: std::collections::BTreeSet<SupportedParam>,
    pub(super) can_disable: bool,
}

pub(super) fn project(
    contract: &ResolvedContract,
    scope: &Applicability,
    adapter: Adapter,
    now: Timestamp,
) -> Result<(GenerationCapabilities, Quirks, Negatives), ProviderError> {
    let (caps, negatives) = capabilities(contract)?;
    Ok((caps, dialect(contract, scope, adapter, now)?, negatives))
}

/// Quirks are asserted deviations, not restatements of normal wire behavior:
/// the reference preset already implements the protocol, so only evidence that
/// claims a deviation enters the profile. Generation facts are used to detect a
/// contradiction with an asserted deviation, never to invent one.
fn dialect(
    native: &ResolvedContract,
    scope: &Applicability,
    adapter: Adapter,
    now: Timestamp,
) -> Result<Quirks, EvidenceError> {
    let dialect =
        effective_for(&native.quirks, scope, &now).map_err(|_| EvidenceError::Ambiguous)?;
    validate_against_facts(&dialect, native)?;
    if dialect.iter().any(|value| !adapter.supports(value)) {
        return Err(EvidenceError::Unsupported);
    }
    Ok(dialect)
}

/// Every asserted quirk must agree with the established generation facts
/// of the same category; agreement with the adapter is not enough.
pub(super) fn validate_against_facts(
    dialect: &Quirks,
    native: &ResolvedContract,
) -> Result<(), EvidenceError> {
    let Some(generation) = native.generation.as_ref() else {
        return Ok(());
    };
    for fact in [
        known(&generation.streaming.framing)?
            .copied()
            .map(Quirk::StreamFraming),
        known(&generation.streaming.termination)?
            .copied()
            .map(Quirk::StreamTermination),
        known(&generation.streaming.usage)?
            .copied()
            .map(Quirk::StreamUsageMode),
        known(&generation.reasoning.format)?
            .cloned()
            .map(Quirk::ReasoningFormat),
        known(&generation.reasoning.replay)?
            .copied()
            .map(Quirk::ReasoningReplay),
        known(&generation.reasoning.control)?
            .cloned()
            .map(Quirk::ThinkingControl),
        known(&generation.tools.arguments)?
            .copied()
            .map(Quirk::ToolCallArgumentsFormat),
    ] {
        cross_check(dialect, fact)?;
    }
    Ok(())
}

/// An asserted deviation and a resolved generation fact must not disagree.
fn cross_check(asserted: &Quirks, fact: Option<Quirk>) -> Result<(), EvidenceError> {
    let Some(fact) = fact else { return Ok(()) };
    let category = quirk_category(&fact).ok_or(EvidenceError::Unsupported)?;
    if let Some(other) = asserted
        .iter()
        .find(|quirk| quirk_category(quirk) == Some(category))
        && other != &fact
    {
        return Err(EvidenceError::Disputed);
    }
    Ok(())
}

/// What the resolved evidence declares about this surface, before operation facts.
fn declared(
    generation: &icr::records::GenerationContract,
) -> Result<
    (
        GenerationCapabilitiesBuilder,
        GenerationSupportBuilder,
        Negatives,
    ),
    EvidenceError,
> {
    let mut caps = GenerationCapabilities::builder();
    let mut params = GenerationSupport::builder();
    let mut negatives = Negatives::default();
    // This composition exposes text I/O only. Other modalities are not negated
    // facts; they simply are not granted by this host's generation profile.
    // Established-true declares text, established-false refuses the whole
    // composition, and unknown or absent stays absent so an authorized
    // declaration can complete exactly that property.
    for (side, modalities) in [&generation.input, &generation.output].iter().enumerate() {
        let present = match modalities.get(&Modality::Text) {
            Some(entry) => match known(entry)? {
                Some(&true) => true,
                Some(&false) => return Err(EvidenceError::Unsupported),
                None => false,
            },
            None => false,
        };
        if present {
            caps = if side == 0 {
                caps.input(Modality::Text)
            } else {
                caps.output(Modality::Text)
            };
        }
    }
    match known(&generation.tools.calling)? {
        Some(&true) => {
            caps = caps.tool_kind(ToolKind::Function);
            params = params.supported(SupportedParam::Tools);
            match known(&generation.tools.parallel_calls)? {
                Some(&true) => caps = caps.feature(Feature::ParallelToolCalls),
                Some(&false) => {
                    negatives.features.insert(Feature::ParallelToolCalls);
                }
                None => {}
            }
        }
        Some(&false) => {
            negatives.tool_kinds.insert(ToolKind::Function);
            negatives.params.insert(SupportedParam::Tools);
        }
        None => {}
    }
    for (mode, support) in &generation.structured_outputs {
        match known(support)? {
            Some(&OutputSupport::Supported) => {
                caps = caps.structured_output(*mode);
                params = params.supported(SupportedParam::StructuredOutput);
            }
            Some(&OutputSupport::Unsupported) => {
                negatives.structured.insert(*mode);
            }
            Some(&OutputSupport::Preview) | None => {}
        }
    }
    if let Some(limit) = known(&generation.limits.context_window)? {
        caps = caps.max_context(limit.get());
    }
    if let Some(limit) = known(&generation.limits.max_output_tokens)? {
        caps = caps.max_output(limit.get());
        params = params.supported(SupportedParam::MaxOutputTokens);
    }
    Ok((caps, params, negatives))
}

fn capabilities(
    native: &ResolvedContract,
) -> Result<(GenerationCapabilities, Negatives), ProviderError> {
    let Some(generation) = native.generation.as_ref() else {
        return Ok((
            GenerationCapabilities::builder().build()?,
            Negatives::default(),
        ));
    };
    let (caps, params, mut negatives) = declared(generation)?;
    let reasoning = Reasoning::builder();
    let empty: std::collections::BTreeMap<String, icr::knowledge::Knowledge<OperationFact>> =
        std::collections::BTreeMap::new();
    let facts = native
        .operation_description
        .as_ref()
        .map_or(&empty, |info| &info.facts);
    let (caps, params, reasoning) =
        apply_facts(caps, params, reasoning, &mut negatives, generation, facts)?;
    Ok((
        caps.generation(params.build())
            .reasoning(reasoning.build()?)
            .build()?,
        negatives,
    ))
}

fn apply_facts(
    mut caps: GenerationCapabilitiesBuilder,
    mut params: GenerationSupportBuilder,
    mut reasoning: norte::ReasoningBuilder,
    negatives: &mut Negatives,
    generation: &icr::records::GenerationContract,
    facts: &std::collections::BTreeMap<String, icr::knowledge::Knowledge<OperationFact>>,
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
            // - request validation and continuity, owned by the adapter's request
            //   preparation and continuity adapters (incompatible parameters,
            //   function requirements, prior thinking, continuation, signature
            //   replay, stream usage decoding);
            // - the remaining feature flags describe request policies (cache keys,
            //   file downloads, refusal shape) that no capability field owns.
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
            | OperationFact::PriorThinking { .. }
            | OperationFact::FunctionRequirement { .. }
            | OperationFact::Incompatible { .. }
            | OperationFact::Continuation { .. }
            | OperationFact::SignatureReplay { .. }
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

/// Feature and cache facts with an executable capability field. Returns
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
            }
            if *explicit {
                *caps = std::mem::take(caps).cache_mechanism(CacheMechanism::Explicit);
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

#[cfg(test)]
mod tests {
    use super::*;
    use norte::http::{Quirk, Quirks, StreamTermination};

    fn asserted(quirk: Quirk) -> Quirks {
        let mut quirks = Quirks::new();
        quirks.insert(quirk);
        quirks
    }

    #[test]
    fn contradictory_stream_termination_is_disputed() {
        let asserted = asserted(Quirk::StreamTermination(
            StreamTermination::SentinelRequired,
        ));
        assert!(matches!(
            cross_check(
                &asserted,
                Some(Quirk::StreamTermination(
                    StreamTermination::FinishEventRequired
                ))
            ),
            Err(EvidenceError::Disputed)
        ));
        assert!(
            cross_check(
                &asserted,
                Some(Quirk::StreamTermination(
                    StreamTermination::SentinelRequired
                ))
            )
            .is_ok()
        );
        assert!(cross_check(&asserted, None).is_ok());
    }
}
