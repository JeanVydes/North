//! Private capability-projection regressions loaded by the unit-test build.

use super::super::super::Adapter;
use super::super::super::evidence::EvidenceError;
use super::super::{Negatives, ProviderError};
use super::{declared, facts::apply_facts};
use icr::knowledge::Knowledge;
use icr::records::{OperationFact, Parameter};
use norte::CacheMechanism;
use std::collections::BTreeMap;

#[derive(serde::Deserialize)]
struct Meta {
    packages: Vec<Pkg>,
}

#[derive(serde::Deserialize)]
struct Pkg {
    name: String,
    manifest_path: std::path::PathBuf,
}

fn load_contract(id: &str) -> icr::records::Contract {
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
        .find(|c| c.id.as_str() == id)
        .expect("contract")
        .clone()
}

fn empty_generation() -> icr::records::GenerationContract {
    // Minimal shape is complex (Knowledge-wrapped); load from real registry.
    load_contract("openai/gpt-6.3-astra/chat-completions")
        .generation
        .expect("generation")
}

fn run_facts(
    adapter: Adapter,
    facts: &BTreeMap<String, Knowledge<OperationFact>>,
) -> Result<Negatives, ProviderError> {
    let generation = empty_generation();
    let overrides = crate::provider::evidence::PartialCapabilities::default();
    let (mut partial, mut negatives) = declared(&generation, &overrides).expect("declared");
    apply_facts(&mut partial, &mut negatives, facts, adapter, &overrides)?;
    Ok(negatives)
}

fn known_fact(fact: OperationFact) -> BTreeMap<String, Knowledge<OperationFact>> {
    use icr::{
        evidence::{EvidenceRef, EvidenceRefs, SourceLocator},
        identity::SourceRevisionId,
        knowledge::Claim,
    };
    let evidence = EvidenceRefs::new([EvidenceRef::Source {
        revision: "fixture".parse::<SourceRevisionId>().expect("revision"),
        locator: SourceLocator::Section {
            heading: "fixture".to_owned(),
        },
    }])
    .expect("evidence");
    BTreeMap::from([(
        "f".to_owned(),
        Knowledge::Established(Claim::new(fact, evidence)),
    )])
}

#[test]
fn cache_writes_false_records_negatives() {
    let negatives = run_facts(
        Adapter::Chat,
        &known_fact(OperationFact::CacheWrites {
            max: std::num::NonZeroU64::new(4).expect("nz"),
            default_seconds: std::num::NonZeroU64::new(1800).expect("nz"),
            automatic: false,
            explicit: false,
        }),
    )
    .expect("must not fail");
    assert!(negatives.cache.contains(&CacheMechanism::Automatic));
    assert!(negatives.cache.contains(&CacheMechanism::Explicit));
}

#[test]
fn incompatible_previous_response_id_conversation_is_accepted() {
    let result = run_facts(
        Adapter::Responses,
        &known_fact(OperationFact::Incompatible {
            left: Parameter::PreviousResponseId,
            right: Parameter::Conversation,
        }),
    );
    assert!(result.is_ok());
    let chat = run_facts(
        Adapter::Chat,
        &known_fact(OperationFact::Incompatible {
            left: Parameter::PreviousResponseId,
            right: Parameter::Conversation,
        }),
    );
    assert!(matches!(
        chat,
        Err(ProviderError::Evidence(EvidenceError::Unsupported))
    ));
}

#[test]
fn incompatible_not_natively_guaranteed_is_rejected() {
    let result = run_facts(
        Adapter::Chat,
        &known_fact(OperationFact::Incompatible {
            left: Parameter::JsonSchema,
            right: Parameter::Citations,
        }),
    );
    assert!(matches!(
        result,
        Err(ProviderError::Evidence(EvidenceError::Unsupported))
    ));
}

#[test]
fn function_requirement_is_rejected_when_function_tools_enabled() {
    let fact = known_fact(OperationFact::FunctionRequirement {
        reasoning: icr::records::RequiredReasoning::Disabled {},
    });
    let overrides = crate::provider::evidence::PartialCapabilities::default();
    let mut partial = crate::provider::evidence::PartialCapabilities::default();
    let mut negatives = Negatives::default();
    let result = apply_facts(
        &mut partial,
        &mut negatives,
        &fact,
        Adapter::Chat,
        &overrides,
    );
    assert!(matches!(
        result,
        Err(ProviderError::Evidence(EvidenceError::Unsupported))
    ));
    // Vacuously safe when the contract explicitly establishes tools.calling == false.
    assert!(run_facts(Adapter::Chat, &fact).is_ok());
}

#[test]
fn signature_replay_is_rejected_explicitly() {
    let result = run_facts(
        Adapter::Chat,
        &known_fact(OperationFact::SignatureReplay {
            placement: icr::records::Placement::OriginalPart,
            first_parallel_only: Some(false),
        }),
    );
    assert!(matches!(
        result,
        Err(ProviderError::Evidence(EvidenceError::Unsupported))
    ));
}

#[path = "capability_projection_facts.rs"]
mod facts_tests;
#[path = "capability_reconciliation.rs"]
mod reconciliation;
