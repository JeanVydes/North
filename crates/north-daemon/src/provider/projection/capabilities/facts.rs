//! Project executable operation facts into partial SDK capability values.

use super::super::super::{
    Adapter, ProviderError,
    evidence::{EvidenceError, PartialCapabilities, known},
};
use super::super::Negatives;
use icr::{
    knowledge::Knowledge,
    records::{Feature as IcrFeature, OperationFact, Parameter, Strategy},
};
use norte::{CacheMechanism, Feature, SupportedParam};
use std::collections::BTreeMap;

pub(super) fn apply_facts(
    capabilities: &mut PartialCapabilities,
    negatives: &mut Negatives,
    facts: &BTreeMap<String, Knowledge<OperationFact>>,
    adapter: Adapter,
    overrides: &PartialCapabilities,
) -> Result<(), ProviderError> {
    for knowledge in facts.values() {
        let fact = match known(knowledge) {
            Ok(Some(fact)) => fact,
            Ok(None) => continue,
            Err(EvidenceError::Disputed) if disputed_is_overridden(knowledge, overrides) => {
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        if fact_is_overridden(fact, overrides) {
            continue;
        }
        if apply_feature(fact, capabilities, negatives) {
            continue;
        }
        match fact {
            OperationFact::ReasoningEfforts { levels } => {
                let reasoning = capabilities.reasoning.get_or_insert_default();
                reasoning.supported = Some(true);
                reasoning.efforts = Some(levels.iter().copied().collect());
                parameter(capabilities, SupportedParam::ReasoningEffort);
            }
            OperationFact::MinOutputTokens { min } => {
                capabilities.min_output = Some(min.get());
            }
            OperationFact::InputTokens { max } => {
                capabilities.max_input = Some(max.get());
            }
            OperationFact::Incompatible { left, right }
                if incompatible_guaranteed(adapter, *left, *right) => {}
            OperationFact::Incompatible { .. }
            | OperationFact::PriorThinking { .. }
            | OperationFact::FunctionRequirement { .. }
            | OperationFact::SignatureReplay { .. } => {
                return Err(EvidenceError::Unsupported.into());
            }
            OperationFact::Continuation {
                strategy:
                    Strategy::StoredResponseId
                    | Strategy::StatelessEncryptedItems
                    | Strategy::LastReasoningBeforeAssistant,
            } => return Err(EvidenceError::Unsupported.into()),
            OperationFact::BatchOutputTokens { .. }
            | OperationFact::EmbeddingDimensions { .. }
            | OperationFact::EmbeddingInputs { .. }
            | OperationFact::DecisionQuestions { .. }
            | OperationFact::DecisionOptions { .. }
            | OperationFact::DecisionKinds { .. }
            | OperationFact::DecisionImages { .. }
            | OperationFact::FileLimits { .. }
            | OperationFact::PreviewFileLimits { .. }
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
            | OperationFact::Continuation {
                strategy: Strategy::FullMessages,
            }
            | OperationFact::Feature { .. } => {}
        }
    }
    Ok(())
}

fn disputed_is_overridden(
    knowledge: &Knowledge<OperationFact>,
    overrides: &PartialCapabilities,
) -> bool {
    let Some(dispute) = knowledge.as_disputed() else {
        return false;
    };
    dispute
        .entries()
        .iter()
        .all(|claim| fact_is_overridden(claim.value(), overrides))
}

fn fact_is_overridden(fact: &OperationFact, overrides: &PartialCapabilities) -> bool {
    match fact {
        OperationFact::ReasoningEfforts { .. } => overrides
            .reasoning
            .as_ref()
            .is_some_and(|value| value.efforts.is_some()),
        OperationFact::MinOutputTokens { .. } => overrides.min_output.is_some(),
        OperationFact::InputTokens { .. } => overrides.max_input.is_some(),
        OperationFact::DefaultEffort { .. } => overrides
            .reasoning
            .as_ref()
            .is_some_and(|value| value.default_effort.is_some()),
        OperationFact::Feature {
            feature: IcrFeature::ReasoningDisabled,
            ..
        } => overrides
            .reasoning
            .as_ref()
            .is_some_and(|value| value.can_disable.is_some()),
        OperationFact::Feature {
            feature:
                IcrFeature::ForcedToolChoice
                | IcrFeature::PromptCacheKey
                | IcrFeature::OutputIncludesReasoning,
            ..
        } => overrides.features.is_some(),
        OperationFact::Feature {
            feature: IcrFeature::ImplicitCache | IcrFeature::ExplicitCache,
            ..
        }
        | OperationFact::PromptCache { .. }
        | OperationFact::CacheWrites { .. } => overrides.cache.is_some(),
        _ => false,
    }
}

fn apply_feature(
    fact: &OperationFact,
    capabilities: &mut PartialCapabilities,
    negatives: &mut Negatives,
) -> bool {
    match fact {
        OperationFact::Feature {
            feature: IcrFeature::ReasoningDisabled,
            supported,
        } => {
            capabilities.reasoning.get_or_insert_default().can_disable = Some(*supported);
            if *supported {
                capabilities.reasoning.get_or_insert_default().supported = Some(true);
                parameter(capabilities, SupportedParam::Reasoning);
            } else {
                negatives.can_disable = true;
            }
        }
        OperationFact::Feature {
            feature: IcrFeature::ForcedToolChoice,
            supported: true,
        } => feature(capabilities, Feature::ForcedToolChoice),
        OperationFact::Feature {
            feature: IcrFeature::ForcedToolChoice,
            supported: false,
        } => {
            negatives.features.insert(Feature::ForcedToolChoice);
        }
        OperationFact::Feature {
            feature: IcrFeature::PromptCacheKey,
            supported: true,
        } => feature(capabilities, Feature::PromptCacheKey),
        OperationFact::Feature {
            feature: IcrFeature::PromptCacheKey,
            supported: false,
        } => {
            negatives.features.insert(Feature::PromptCacheKey);
        }
        OperationFact::Feature {
            feature: IcrFeature::OutputIncludesReasoning,
            supported: true,
        } => feature(capabilities, Feature::OutputIncludesReasoning),
        OperationFact::Feature {
            feature: IcrFeature::OutputIncludesReasoning,
            supported: false,
        } => {
            negatives.features.insert(Feature::OutputIncludesReasoning);
        }
        OperationFact::Feature {
            feature: IcrFeature::ImplicitCache,
            supported,
        } => cache(
            capabilities,
            negatives,
            CacheMechanism::Automatic,
            *supported,
        ),
        OperationFact::Feature {
            feature: IcrFeature::ExplicitCache,
            supported,
        } => cache(
            capabilities,
            negatives,
            CacheMechanism::Explicit,
            *supported,
        ),
        OperationFact::PromptCache { .. } => {
            cache(capabilities, negatives, CacheMechanism::Automatic, true);
        }
        OperationFact::CacheWrites {
            max,
            automatic,
            explicit,
            ..
        } => {
            if let Ok(count) = u8::try_from(max.get()) {
                capabilities.max_cache_breakpoints = Some(count);
            }
            cache(
                capabilities,
                negatives,
                CacheMechanism::Automatic,
                *automatic,
            );
            cache(capabilities, negatives, CacheMechanism::Explicit, *explicit);
        }
        OperationFact::DefaultEffort { level } => {
            let reasoning = capabilities.reasoning.get_or_insert_default();
            reasoning.supported = Some(true);
            reasoning.default_effort = Some(*level);
            parameter(capabilities, SupportedParam::ReasoningEffort);
        }
        _ => return false,
    }
    true
}

fn cache(
    capabilities: &mut PartialCapabilities,
    negatives: &mut Negatives,
    mechanism: CacheMechanism,
    supported: bool,
) {
    if supported {
        capabilities.cache.get_or_insert_default().insert(mechanism);
    } else {
        negatives.cache.insert(mechanism);
    }
}

fn feature(capabilities: &mut PartialCapabilities, value: Feature) {
    capabilities.features.get_or_insert_default().insert(value);
}

fn parameter(capabilities: &mut PartialCapabilities, value: SupportedParam) {
    capabilities
        .generation
        .get_or_insert_default()
        .supported
        .get_or_insert_default()
        .insert(value);
}

fn incompatible_guaranteed(adapter: Adapter, left: Parameter, right: Parameter) -> bool {
    matches!(adapter, Adapter::Responses)
        && matches!(
            (left, right),
            (Parameter::PreviousResponseId, Parameter::Conversation)
                | (Parameter::Conversation, Parameter::PreviousResponseId)
        )
}
