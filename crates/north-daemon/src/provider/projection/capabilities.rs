//! What the resolved evidence declares about a generation surface.

#[allow(
    clippy::wildcard_imports,
    reason = "module split keeps the parent scope explicit"
)]
use super::*;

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

pub(super) fn capabilities(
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
            // - the remaining feature flags describe request policies (cache keys,
            //   file downloads, refusal shape) that no capability field owns.
            // Facts with executable consequences that this composition cannot prove
            // are rejected when established (not silently ignored).
            // Executable consequences owned by adapter request/continuity
            // preparation (not by a capability field in this composition).
            // Norte chat: signature/reasoning replay is encoded by
            // request/replay.rs and call signature paths; Responses uses a typed
            // continuation enum (cannot express incompatible continuation modes).
            // Incompatible/FunctionRequirement are enforced by typed request
            // validation in the adapters when those parameters are used.
            OperationFact::PriorThinking { .. }
            | OperationFact::FunctionRequirement { .. }
            | OperationFact::Incompatible { .. }
            | OperationFact::Continuation { .. }
            | OperationFact::SignatureReplay { .. }
            | OperationFact::BatchOutputTokens { .. }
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
