//! Exhaustive ICR fact-projection tests (continuation, thinking, context, modalities).

use super::super::super::Adapter;
use super::super::super::Negatives;
use super::super::super::ProviderError;
use super::super::declared;
use super::super::facts::apply_facts;
use super::{known_fact, load_contract};
use crate::provider::evidence::{EvidenceError, PartialCapabilities};
use icr::knowledge::{Claim, Knowledge};
use icr::records::{OperationFact, Strategy, ThinkingPolicy};
use icr::{
    evidence::{EvidenceRef, EvidenceRefs, SourceLocator},
    identity::{ModelKey, SourceRevisionId},
};
use norte::{Modality, ReasoningEffort, ToolKind};
use std::collections::BTreeMap;
use std::num::NonZeroU64;

fn established(fact: OperationFact) -> Knowledge<OperationFact> {
    let evidence = EvidenceRefs::new([EvidenceRef::Source {
        revision: "fixture".parse::<SourceRevisionId>().expect("revision"),
        locator: SourceLocator::Section {
            heading: "fixture".to_owned(),
        },
    }])
    .expect("evidence");
    Knowledge::Established(Claim::new(fact, evidence))
}

#[test]
fn context_tokens_projects_and_respects_override() {
    let facts = known_fact(OperationFact::ContextTokens {
        max: NonZeroU64::new(128_000).expect("nz"),
    });
    let mut caps = PartialCapabilities::default();
    let mut neg = Negatives::default();
    apply_facts(
        &mut caps,
        &mut neg,
        &facts,
        Adapter::Chat,
        &PartialCapabilities::default(),
    )
    .expect("context tokens");
    assert_eq!(caps.max_context, Some(128_000));

    let overrides = PartialCapabilities {
        max_context: Some(64_000),
        ..Default::default()
    };
    let mut caps2 = PartialCapabilities::default();
    apply_facts(&mut caps2, &mut neg, &facts, Adapter::Chat, &overrides).expect("override");
    assert_eq!(caps2.max_context, None);
}

#[test]
fn thinking_policy_projects_conservatively_and_rejects_between_tools_only() {
    let always = known_fact(OperationFact::ThinkingPolicy {
        policy: ThinkingPolicy::AlwaysOn,
        through: None,
    });
    let mut caps = PartialCapabilities::default();
    let mut neg = Negatives::default();
    apply_facts(
        &mut caps,
        &mut neg,
        &always,
        Adapter::Chat,
        &PartialCapabilities::default(),
    )
    .expect("always on");
    assert_eq!(
        caps.reasoning.as_ref().and_then(|r| r.supported),
        Some(true)
    );
    assert_eq!(
        caps.reasoning.as_ref().and_then(|r| r.can_disable),
        Some(false)
    );
    assert!(neg.can_disable);

    let allowed = known_fact(OperationFact::ThinkingPolicy {
        policy: ThinkingPolicy::DisableAllowed,
        through: Some(ReasoningEffort::High),
    });
    let mut caps2 = PartialCapabilities::default();
    let mut neg2 = Negatives::default();
    apply_facts(
        &mut caps2,
        &mut neg2,
        &allowed,
        Adapter::Chat,
        &PartialCapabilities::default(),
    )
    .expect("disable allowed");
    assert_eq!(
        caps2.reasoning.as_ref().and_then(|r| r.can_disable),
        Some(true)
    );

    let between = known_fact(OperationFact::ThinkingPolicy {
        policy: ThinkingPolicy::BetweenToolsOnly,
        through: None,
    });
    let mut caps3 = PartialCapabilities::default();
    let mut neg3 = Negatives::default();
    assert!(matches!(
        apply_facts(
            &mut caps3,
            &mut neg3,
            &between,
            Adapter::Chat,
            &PartialCapabilities::default()
        ),
        Err(ProviderError::Evidence(EvidenceError::Unsupported))
    ));
}

#[test]
fn continuation_strategies_require_adapter_and_stateless_backing() {
    let stateless = known_fact(OperationFact::Continuation {
        strategy: Strategy::StatelessEncryptedItems,
    });
    let mut caps = PartialCapabilities::default();
    let mut neg = Negatives::default();
    apply_facts(
        &mut caps,
        &mut neg,
        &stateless,
        Adapter::Responses,
        &PartialCapabilities::default(),
    )
    .expect("responses supports stateless encrypted");
    assert!(matches!(
        apply_facts(
            &mut caps,
            &mut neg,
            &stateless,
            Adapter::Chat,
            &PartialCapabilities::default()
        ),
        Err(ProviderError::Evidence(EvidenceError::Unsupported))
    ));

    let stored_only = known_fact(OperationFact::Continuation {
        strategy: Strategy::StoredResponseId,
    });
    assert!(matches!(
        apply_facts(
            &mut caps,
            &mut neg,
            &stored_only,
            Adapter::Responses,
            &PartialCapabilities::default()
        ),
        Err(ProviderError::Evidence(EvidenceError::Unsupported))
    ));
    assert!(matches!(
        apply_facts(
            &mut caps,
            &mut neg,
            &stored_only,
            Adapter::Chat,
            &PartialCapabilities::default()
        ),
        Err(ProviderError::Evidence(EvidenceError::Unsupported))
    ));

    let paired = BTreeMap::from([
        (
            "stored".to_owned(),
            established(OperationFact::Continuation {
                strategy: Strategy::StoredResponseId,
            }),
        ),
        (
            "stateless".to_owned(),
            established(OperationFact::Continuation {
                strategy: Strategy::StatelessEncryptedItems,
            }),
        ),
    ]);
    apply_facts(
        &mut caps,
        &mut neg,
        &paired,
        Adapter::Responses,
        &PartialCapabilities::default(),
    )
    .expect("paired stored + stateless allowed on responses");
    assert!(matches!(
        apply_facts(
            &mut caps,
            &mut neg,
            &paired,
            Adapter::Chat,
            &PartialCapabilities::default()
        ),
        Err(ProviderError::Evidence(EvidenceError::Unsupported))
    ));

    let last = known_fact(OperationFact::Continuation {
        strategy: Strategy::LastReasoningBeforeAssistant,
    });
    assert!(matches!(
        apply_facts(
            &mut caps,
            &mut neg,
            &last,
            Adapter::Chat,
            &PartialCapabilities::default()
        ),
        Err(ProviderError::Evidence(EvidenceError::Unsupported))
    ));
}

#[test]
fn prior_thinking_function_requirement_and_real_responses_contract() {
    let source = "anthropic/claude-opus-5-5"
        .parse::<ModelKey>()
        .expect("model key");
    for readable in [false, true] {
        let fact = known_fact(OperationFact::PriorThinking {
            source: source.clone(),
            readable,
        });
        let mut caps = PartialCapabilities::default();
        let mut neg = Negatives::default();
        apply_facts(
            &mut caps,
            &mut neg,
            &fact,
            Adapter::Responses,
            &PartialCapabilities::default(),
        )
        .expect("conservative same-model policy handles prior thinking");
        assert!(caps.reasoning.is_none());
    }

    let req = known_fact(OperationFact::FunctionRequirement {
        reasoning: icr::records::RequiredReasoning::Disabled {},
    });
    let mut caps = PartialCapabilities::default();
    let mut neg_no_tools = Negatives::default();
    neg_no_tools.tool_kinds.insert(ToolKind::Function);
    apply_facts(
        &mut caps,
        &mut neg_no_tools,
        &req,
        Adapter::Chat,
        &PartialCapabilities::default(),
    )
    .expect("vacuously safe when tools unsupported");

    let mut neg_tools = Negatives::default();
    assert!(matches!(
        apply_facts(
            &mut caps,
            &mut neg_tools,
            &req,
            Adapter::Chat,
            &PartialCapabilities::default()
        ),
        Err(ProviderError::Evidence(EvidenceError::Unsupported))
    ));

    // Real ICR Responses contract projects cleanly (including stateless+stored continuation).
    let contract = load_contract("openai/gpt-6.3-astra/responses");
    let generation = contract.generation.as_ref().expect("gen");
    let overrides = PartialCapabilities::default();
    let (mut partial, mut neg) = declared(generation, &overrides).expect("declared");
    let op = contract
        .wire
        .operations
        .iter()
        .find(|o| o.operation == norte::InferenceOperation::Generation)
        .expect("op");
    apply_facts(
        &mut partial,
        &mut neg,
        &op.facts,
        Adapter::Responses,
        &overrides,
    )
    .expect("real responses contract projects");
    assert!(
        partial
            .modalities
            .as_ref()
            .and_then(|m| m.input.as_ref())
            .is_some_and(|i| { i.contains_key(&Modality::Text) })
    );
}
