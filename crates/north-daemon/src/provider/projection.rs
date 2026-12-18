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

pub(super) fn project(
    contract: &ResolvedContract,
    scope: &Applicability,
    adapter: Adapter,
    now: Timestamp,
) -> Result<(GenerationCapabilities, Quirks), ProviderError> {
    Ok((
        capabilities(contract)?,
        dialect(contract, scope, adapter, now)?,
    ))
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
    let Some(generation) = native.generation.as_ref() else {
        if dialect.iter().any(|value| !adapter.supports(value)) {
            return Err(EvidenceError::Unsupported);
        }
        return Ok(dialect);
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
        cross_check(&dialect, fact)?;
    }
    if dialect.iter().any(|value| !adapter.supports(value)) {
        return Err(EvidenceError::Unsupported);
    }
    Ok(dialect)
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
) -> Result<(GenerationCapabilitiesBuilder, GenerationSupportBuilder), EvidenceError> {
    let mut caps = GenerationCapabilities::builder();
    let mut params = GenerationSupport::builder();
    // This composition exposes text I/O only. Other modalities are not negated
    // facts; they simply are not granted by this host's generation profile.
    // Established-false is a real refusal; absent knowledge is left absent so
    // an authorized declaration can complete exactly that property.
    for (side, modalities) in [&generation.input, &generation.output].iter().enumerate() {
        match modalities.get(&Modality::Text) {
            Some(text) if known(text)? == Some(&false) => {
                return Err(EvidenceError::Unsupported);
            }
            Some(_) => {
                caps = if side == 0 {
                    caps.input(Modality::Text)
                } else {
                    caps.output(Modality::Text)
                };
            }
            None => {}
        }
    }
    if known(&generation.tools.calling)? == Some(&true) {
        caps = caps.tool_kind(ToolKind::Function);
        params = params.supported(SupportedParam::Tools);
        if known(&generation.tools.parallel_calls)? == Some(&true) {
            caps = caps.feature(Feature::ParallelToolCalls);
        }
    }
    for (mode, support) in &generation.structured_outputs {
        if known(support)? == Some(&OutputSupport::Supported) {
            caps = caps.structured_output(*mode);
            params = params.supported(SupportedParam::StructuredOutput);
        }
    }
    if let Some(limit) = known(&generation.limits.context_window)? {
        caps = caps.max_context(limit.get());
    }
    if let Some(limit) = known(&generation.limits.max_output_tokens)? {
        caps = caps.max_output(limit.get());
        params = params.supported(SupportedParam::MaxOutputTokens);
    }
    Ok((caps, params))
}

fn capabilities(native: &ResolvedContract) -> Result<GenerationCapabilities, ProviderError> {
    let Some(generation) = native.generation.as_ref() else {
        return Ok(GenerationCapabilities::builder().build()?);
    };
    let (mut caps, mut params) = declared(generation)?;
    let mut reasoning = Reasoning::builder();
    let empty: std::collections::BTreeMap<String, icr::knowledge::Knowledge<OperationFact>> =
        std::collections::BTreeMap::new();
    let facts = native
        .operation_description
        .as_ref()
        .map_or(&empty, |info| &info.facts);
    for assertion in facts.values() {
        let Some(fact) = known(assertion)? else {
            continue;
        };
        match fact {
            OperationFact::ReasoningEfforts { levels } => {
                reasoning = reasoning.supported(true).efforts(levels.iter().copied());
                params = params.supported(SupportedParam::ReasoningEffort);
            }
            OperationFact::Feature {
                feature: icr::records::Feature::ReasoningDisabled,
                supported,
            } => {
                if *supported {
                    reasoning = reasoning.supported(true).can_disable(true);
                    params = params.supported(SupportedParam::Reasoning);
                }
            }
            OperationFact::Feature {
                feature: icr::records::Feature::ForcedToolChoice,
                supported: true,
            } => {
                caps = caps.feature(Feature::ForcedToolChoice);
            }
            OperationFact::Feature {
                feature: icr::records::Feature::ImplicitCache,
                supported: true,
            } => {
                caps = caps.cache_mechanism(CacheMechanism::Automatic);
            }
            OperationFact::Feature {
                feature: icr::records::Feature::ExplicitCache,
                supported: true,
            } => {
                caps = caps.cache_mechanism(CacheMechanism::Explicit);
            }
            OperationFact::PromptCache { .. } => {
                caps = caps.cache_mechanism(CacheMechanism::Automatic);
            }
            OperationFact::CacheWrites {
                automatic,
                explicit,
                ..
            } => {
                if *automatic {
                    caps = caps.cache_mechanism(CacheMechanism::Automatic);
                }
                if *explicit {
                    caps = caps.cache_mechanism(CacheMechanism::Explicit);
                }
            }
            OperationFact::MinOutputTokens { min } => {
                // The SDK cannot express a minimum, so only contradictory evidence is
                // rejected: an established ceiling below the required minimum can never
                // be satisfied. A request below it is the provider's own rejection.
                if let Some(limit) = known(&generation.limits.max_output_tokens)?
                    && limit.get() < min.get()
                {
                    return Err(EvidenceError::Disputed.into());
                }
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
            | OperationFact::RetentionDays { .. }
            | OperationFact::Feature { .. } => {}
        }
    }
    Ok(caps
        .generation(params.build())
        .reasoning(reasoning.build()?)
        .build()?)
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
