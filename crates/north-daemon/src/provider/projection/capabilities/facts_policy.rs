//! Helper rules for projecting ICR policy, continuation, and feature facts.

use super::super::super::{
    Adapter,
    evidence::{EvidenceError, PartialCapabilities, known},
};
use super::super::Negatives;
use icr::{
    knowledge::Knowledge,
    records::{OperationFact, Parameter, Strategy, ThinkingPolicy},
};
use norte::{CacheMechanism, Feature, SupportedParam};
use std::collections::BTreeMap;

pub(super) fn has_stateless_strategy(facts: &BTreeMap<String, Knowledge<OperationFact>>) -> bool {
    facts.values().any(|knowledge| {
        matches!(
            known(knowledge),
            Ok(Some(OperationFact::Continuation {
                strategy: Strategy::StatelessEncryptedItems | Strategy::FullMessages,
            }))
        )
    })
}

pub(super) fn continuation_supported(
    adapter: Adapter,
    strategy: Strategy,
    has_stateless_continuation: bool,
) -> bool {
    match strategy {
        Strategy::FullMessages => true,
        Strategy::StatelessEncryptedItems => matches!(adapter, Adapter::Responses),
        Strategy::StoredResponseId => {
            matches!(adapter, Adapter::Responses) && has_stateless_continuation
        }
        Strategy::LastReasoningBeforeAssistant => false,
    }
}

pub(super) fn apply_thinking_policy(
    policy: ThinkingPolicy,
    capabilities: &mut PartialCapabilities,
    negatives: &mut Negatives,
    overrides: &PartialCapabilities,
) -> Result<(), EvidenceError> {
    let can_disable_overridden = overrides
        .reasoning
        .as_ref()
        .is_some_and(|v| v.can_disable.is_some());
    match policy {
        ThinkingPolicy::AlwaysOn => {
            let reasoning = capabilities.reasoning.get_or_insert_default();
            reasoning.supported = Some(true);
            if !can_disable_overridden {
                reasoning.can_disable = Some(false);
                negatives.can_disable = true;
            }
            Ok(())
        }
        ThinkingPolicy::DisableAllowed => {
            let reasoning = capabilities.reasoning.get_or_insert_default();
            reasoning.supported = Some(true);
            if !can_disable_overridden {
                reasoning.can_disable = Some(true);
                parameter(capabilities, SupportedParam::Reasoning);
            }
            Ok(())
        }
        ThinkingPolicy::BetweenToolsOnly => Err(EvidenceError::Unsupported),
    }
}

pub(super) fn cache(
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

pub(super) fn feature(capabilities: &mut PartialCapabilities, value: Feature) {
    capabilities.features.get_or_insert_default().insert(value);
}

pub(super) fn parameter(capabilities: &mut PartialCapabilities, value: SupportedParam) {
    capabilities
        .generation
        .get_or_insert_default()
        .supported
        .get_or_insert_default()
        .insert(value);
}

pub(super) fn incompatible_guaranteed(adapter: Adapter, left: Parameter, right: Parameter) -> bool {
    matches!(adapter, Adapter::Responses)
        && matches!(
            (left, right),
            (Parameter::PreviousResponseId, Parameter::Conversation)
                | (Parameter::Conversation, Parameter::PreviousResponseId)
        )
}
