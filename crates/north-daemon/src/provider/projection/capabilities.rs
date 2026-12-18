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

#[allow(
    clippy::match_same_arms,
    reason = "accepted continuations and ignored facts are both no-ops but must stay distinct from rejection"
)]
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
            // Incompatible parameters are only accepted when the native contract
            // makes the combination unrepresentable. Responses continuation is a
            // typed enum (PreviousResponseId | Conversation), so this pair cannot
            // be expressed. Other incompatibilities are rejected explicitly.
            OperationFact::Incompatible { left, right }
                if incompatible_guaranteed(*left, *right) => {}
            // Continuation strategies natively guaranteed by the supported
            // adapters: Responses typed continuation/state, and chat full-message
            // history as the normal request shape.
            OperationFact::Continuation {
                strategy:
                    icr::records::Strategy::StoredResponseId
                    | icr::records::Strategy::StatelessEncryptedItems
                    | icr::records::Strategy::FullMessages,
            } => {}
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

fn incompatible_guaranteed(left: icr::records::Parameter, right: icr::records::Parameter) -> bool {
    use icr::records::Parameter::{Conversation, PreviousResponseId};
    matches!(
        (left, right),
        (PreviousResponseId, Conversation) | (Conversation, PreviousResponseId)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use icr::knowledge::Knowledge;
    use icr::records::{OperationFact, Parameter, Strategy};
    use std::collections::BTreeMap;

    fn empty_generation() -> icr::records::GenerationContract {
        // Minimal shape is complex (Knowledge-wrapped); load from real registry.
        let host = String::from_utf8(
            std::process::Command::new("rustc")
                .arg("-vV")
                .output()
                .expect("rustc")
                .stdout,
        )
        .expect("utf8");
        let host = host
            .lines()
            .find_map(|l| l.strip_prefix("host: "))
            .expect("host");
        let out = std::process::Command::new(env!("CARGO"))
            .args([
                "metadata",
                "--format-version",
                "1",
                "--frozen",
                "--filter-platform",
                host,
            ])
            .output()
            .expect("metadata");
        #[derive(serde::Deserialize)]
        struct Meta {
            packages: Vec<Pkg>,
        }
        #[derive(serde::Deserialize)]
        struct Pkg {
            name: String,
            manifest_path: std::path::PathBuf,
        }
        let meta: Meta = serde_json::from_slice(&out.stdout).expect("meta");
        let pkg = meta
            .packages
            .into_iter()
            .find(|p| p.name == "icr")
            .expect("icr");
        let path = pkg
            .manifest_path
            .ancestors()
            .nth(3)
            .expect("layout")
            .join("registry");
        let reg = icr::Registry::load(&path).expect("registry");
        reg.contracts()
            .values()
            .find(|c| c.id.as_str() == "openai/gpt-6.3-astra/chat-completions")
            .expect("contract")
            .generation
            .clone()
            .expect("generation")
    }

    fn run_facts(
        facts: BTreeMap<String, Knowledge<OperationFact>>,
    ) -> Result<Negatives, ProviderError> {
        let generation = empty_generation();
        let (caps, params, mut negatives) = declared(&generation).expect("declared");
        let reasoning = Reasoning::builder();
        let _ = apply_facts(caps, params, reasoning, &mut negatives, &generation, &facts)?;
        Ok(negatives)
    }

    fn known_fact(fact: OperationFact) -> BTreeMap<String, Knowledge<OperationFact>> {
        let mut m = BTreeMap::new();
        let k: Knowledge<OperationFact> = serde_json::from_value(serde_json::json!({
            "state": "established",
            "value": fact,
            "evidence": [{"kind":"source","revision":"r","locator":{"kind":"section","heading":"h"}}]
        }))
        .expect("knowledge");
        m.insert("f".to_owned(), k);
        m
    }

    #[test]
    fn cache_writes_false_records_negatives() {
        let negatives = run_facts(known_fact(OperationFact::CacheWrites {
            max: std::num::NonZeroU64::new(4).expect("nz"),
            default_seconds: std::num::NonZeroU64::new(1800).expect("nz"),
            automatic: false,
            explicit: false,
        }))
        .expect("must not fail");
        assert!(negatives.cache.contains(&CacheMechanism::Automatic));
        assert!(negatives.cache.contains(&CacheMechanism::Explicit));
    }

    #[test]
    fn incompatible_previous_response_id_conversation_is_accepted() {
        let result = run_facts(known_fact(OperationFact::Incompatible {
            left: Parameter::PreviousResponseId,
            right: Parameter::Conversation,
        }));
        assert!(result.is_ok());
    }

    #[test]
    fn incompatible_not_natively_guaranteed_is_rejected() {
        let result = run_facts(known_fact(OperationFact::Incompatible {
            left: Parameter::JsonSchema,
            right: Parameter::Citations,
        }));
        assert!(matches!(
            result,
            Err(ProviderError::Evidence(EvidenceError::Unsupported))
        ));
    }

    #[test]
    fn function_requirement_is_rejected_explicitly() {
        let result = run_facts(known_fact(OperationFact::FunctionRequirement {
            reasoning: icr::records::RequiredReasoning::Disabled {},
        }));
        assert!(matches!(
            result,
            Err(ProviderError::Evidence(EvidenceError::Unsupported))
        ));
    }

    #[test]
    fn continuation_stored_response_id_is_accepted() {
        let result = run_facts(known_fact(OperationFact::Continuation {
            strategy: Strategy::StoredResponseId,
        }));
        assert!(result.is_ok());
    }

    #[test]
    fn signature_replay_is_rejected_explicitly() {
        let result = run_facts(known_fact(OperationFact::SignatureReplay {
            placement: icr::records::Placement::OriginalPart,
            first_parallel_only: Some(false),
        }));
        assert!(matches!(
            result,
            Err(ProviderError::Evidence(EvidenceError::Unsupported))
        ));
    }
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
