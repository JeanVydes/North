//! Private effective-capability regressions; no public capability accessor exists.

use super::{declared, empty_generation};
use crate::provider::{evidence::PartialCapabilities, reconcile::merge_caps};
use icr::records::GenerationContract;
use norte::{GenerationCapabilities, ParameterSupport, StructuredOutputMode, SupportedParam};

fn effective(
    generation: &GenerationContract,
    overrides: &PartialCapabilities,
) -> GenerationCapabilities {
    let (projected, negatives) = declared(generation, overrides).expect("projection");
    merge_caps(&projected, Some(overrides), &negatives).expect("reconciliation")
}

#[test]
fn omitted_related_properties_keep_their_inherited_capabilities() {
    let generation = empty_generation();
    let inherited = effective(&generation, &PartialCapabilities::default());
    assert_eq!(
        inherited
            .generation()
            .support(SupportedParam::MaxOutputTokens),
        ParameterSupport::Supported
    );
    assert_eq!(
        inherited
            .generation()
            .support(SupportedParam::StructuredOutput),
        ParameterSupport::Supported
    );
    assert!(
        inherited
            .structured_output()
            .contains(&StructuredOutputMode::JsonSchema)
    );
}

#[test]
fn max_output_override_preserves_structured_output() {
    let generation = empty_generation();
    let inherited = effective(&generation, &PartialCapabilities::default());
    let overridden = effective(
        &generation,
        &PartialCapabilities {
            max_output: Some(4096),
            ..PartialCapabilities::default()
        },
    );
    assert_eq!(overridden.max_output(), Some(4096));
    assert_eq!(
        overridden.structured_output(),
        inherited.structured_output()
    );
    assert_eq!(
        overridden
            .generation()
            .support(SupportedParam::StructuredOutput),
        ParameterSupport::Supported
    );
    assert_eq!(
        overridden
            .generation()
            .support(SupportedParam::MaxOutputTokens),
        ParameterSupport::Supported
    );
}

#[test]
fn structured_output_override_preserves_output_limit_and_empty_removes_support() {
    let generation = empty_generation();
    let inherited = effective(&generation, &PartialCapabilities::default());
    let overridden = effective(
        &generation,
        &PartialCapabilities {
            structured_output: Some(std::collections::BTreeSet::from([
                StructuredOutputMode::StrictSchema,
            ])),
            ..PartialCapabilities::default()
        },
    );
    assert_eq!(overridden.max_output(), inherited.max_output());
    assert!(
        overridden
            .structured_output()
            .contains(&StructuredOutputMode::StrictSchema)
    );
    assert!(
        !overridden
            .structured_output()
            .contains(&StructuredOutputMode::JsonSchema)
    );
    assert_eq!(
        overridden
            .generation()
            .support(SupportedParam::MaxOutputTokens),
        inherited
            .generation()
            .support(SupportedParam::MaxOutputTokens)
    );

    let empty = effective(
        &generation,
        &PartialCapabilities {
            structured_output: Some(std::collections::BTreeSet::new()),
            ..PartialCapabilities::default()
        },
    );
    assert!(empty.structured_output().is_empty());
    assert_eq!(
        empty.generation().support(SupportedParam::StructuredOutput),
        ParameterSupport::Unknown
    );
    assert_eq!(empty.max_output(), inherited.max_output());
    assert_eq!(
        empty.generation().support(SupportedParam::MaxOutputTokens),
        inherited
            .generation()
            .support(SupportedParam::MaxOutputTokens)
    );
}
