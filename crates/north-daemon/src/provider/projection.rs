//! Project confirmed generation facts onto the existing executable SDK types.

use super::{
    ProviderError,
    evidence::{EvidenceError, PartialCapabilities, PartialQuirks, known},
    wire::Adapter,
};
use icr::{
    ResolvedContract,
    knowledge::Applicability,
    records::{QuirkCategory, effective_for_excluding, quirk_category},
};
use jiff::Timestamp;

mod capabilities;
use capabilities::capabilities;
use norte::{
    CacheMechanism, Feature, SupportedParam, ToolKind,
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
    pub(super) text_input: bool,
    pub(super) text_output: bool,
}

pub(super) fn project(
    contract: &ResolvedContract,
    scope: &Applicability,
    adapter: Adapter,
    now: Timestamp,
    declared_capabilities: Option<&PartialCapabilities>,
    declared_quirks: Option<&PartialQuirks>,
) -> Result<(PartialCapabilities, Quirks, Negatives), ProviderError> {
    let empty = PartialCapabilities::default();
    let overrides = declared_capabilities.unwrap_or(&empty);
    let (caps, negatives) = capabilities(contract, adapter, overrides)?;
    let quirks = dialect(contract, scope, now, declared_quirks)?;
    validate_against_facts(&quirks, contract, declared_quirks)?;
    Ok((caps, quirks, negatives))
}

fn validate_quirks(quirks: &Quirks) -> Result<(), EvidenceError> {
    let mut categories = std::collections::BTreeSet::new();
    for quirk in quirks {
        let category = quirk_category(quirk).ok_or(EvidenceError::Unsupported)?;
        if !categories.insert(category) {
            return Err(EvidenceError::Disputed);
        }
    }
    Ok(())
}

/// Quirks are asserted deviations, not restatements of normal wire behavior:
/// the reference preset already implements the protocol, so only evidence that
/// claims a deviation enters the profile. Selection keeps ICR evidence
/// semantics; reconciliation with the operator and validation against facts
/// and the adapter happen once, after the effective set is known.
fn dialect(
    native: &ResolvedContract,
    scope: &Applicability,
    now: Timestamp,
    declared: Option<&PartialQuirks>,
) -> Result<Quirks, EvidenceError> {
    let categories = overridden_categories(declared)?;
    let effective = match declared.and_then(|value| value.replace.as_ref()) {
        Some(replacement) => replacement.clone(),
        None => effective_for_excluding(&native.quirks, scope, &now, &categories)
            .map_err(|_| EvidenceError::Ambiguous)?,
    };
    apply_quirk_overrides(effective, declared)
}

pub(super) fn custom_quirks(declared: Option<&PartialQuirks>) -> Result<Quirks, EvidenceError> {
    let base = declared
        .and_then(|value| value.replace.as_ref())
        .cloned()
        .unwrap_or_default();
    apply_quirk_overrides(base, declared)
}

fn overridden_categories(
    declared: Option<&PartialQuirks>,
) -> Result<std::collections::BTreeSet<QuirkCategory>, EvidenceError> {
    let mut categories = std::collections::BTreeSet::new();
    if let Some(declared) = declared {
        for change in &declared.categories {
            if !categories.insert(change.category)
                || change
                    .value
                    .as_ref()
                    .is_some_and(|quirk| quirk_category(quirk) != Some(change.category))
            {
                return Err(EvidenceError::Disputed);
            }
        }
    }
    Ok(categories)
}

fn apply_quirk_overrides(
    mut effective: Quirks,
    declared: Option<&PartialQuirks>,
) -> Result<Quirks, EvidenceError> {
    overridden_categories(declared)?;
    if let Some(declared) = declared {
        if declared.replace.is_some()
            && declared.categories.iter().any(|change| {
                declared.replace.as_ref().is_some_and(|replacement| {
                    replacement
                        .iter()
                        .any(|quirk| quirk_category(quirk) == Some(change.category))
                })
            })
        {
            return Err(EvidenceError::Disputed);
        }
        for change in &declared.categories {
            effective.retain(|quirk| quirk_category(quirk) != Some(change.category));
            if let Some(quirk) = &change.value {
                effective.insert(quirk.clone());
            }
        }
    }
    validate_quirks(&effective)?;
    Ok(effective)
}

/// Every effective quirk must agree with the established generation facts of
/// the same category, unless the operator explicitly replaced that category.
pub(super) fn validate_against_facts(
    dialect: &Quirks,
    native: &ResolvedContract,
    declared: Option<&PartialQuirks>,
) -> Result<(), EvidenceError> {
    let Some(generation) = native.generation.as_ref() else {
        return Ok(());
    };
    for fact in [
        fact(
            QuirkCategory::StreamFraming,
            &generation.streaming.framing,
            declared,
            |value| Quirk::StreamFraming(*value),
        )?,
        fact(
            QuirkCategory::StreamTermination,
            &generation.streaming.termination,
            declared,
            |value| Quirk::StreamTermination(*value),
        )?,
        fact(
            QuirkCategory::StreamUsageMode,
            &generation.streaming.usage,
            declared,
            |value| Quirk::StreamUsageMode(*value),
        )?,
        fact(
            QuirkCategory::ReasoningFormat,
            &generation.reasoning.format,
            declared,
            |value| Quirk::ReasoningFormat(value.clone()),
        )?,
        fact(
            QuirkCategory::ReasoningReplay,
            &generation.reasoning.replay,
            declared,
            |value| Quirk::ReasoningReplay(*value),
        )?,
        fact(
            QuirkCategory::ThinkingControl,
            &generation.reasoning.control,
            declared,
            |value| Quirk::ThinkingControl(value.clone()),
        )?,
        fact(
            QuirkCategory::ToolCallArgumentsFormat,
            &generation.tools.arguments,
            declared,
            |value| Quirk::ToolCallArgumentsFormat(*value),
        )?,
    ] {
        cross_check(dialect, fact)?;
    }
    Ok(())
}

fn fact<T>(
    category: QuirkCategory,
    knowledge: &icr::knowledge::Knowledge<T>,
    declared: Option<&PartialQuirks>,
    map: impl FnOnce(&T) -> Quirk,
) -> Result<Option<Quirk>, EvidenceError> {
    if declared.is_some_and(|value| {
        value.replace.is_some()
            || value
                .categories
                .iter()
                .any(|change| change.category == category)
    }) {
        return Ok(None);
    }
    Ok(known(knowledge)?.map(map))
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
