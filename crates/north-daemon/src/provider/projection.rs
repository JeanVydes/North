//! Project confirmed generation facts onto the existing executable SDK types.

use super::{
    ProviderError,
    evidence::{EvidenceError, known},
    wire::Adapter,
};
use icr::{
    ResolvedContract,
    knowledge::Applicability,
    records::{effective_for, quirk_category},
};
use jiff::Timestamp;

mod capabilities;
use capabilities::capabilities;
use norte::{
    CacheMechanism, Feature, GenerationCapabilities, SupportedParam, ToolKind,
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
) -> Result<(GenerationCapabilities, Quirks, Negatives), ProviderError> {
    let (caps, negatives) = capabilities(contract, adapter)?;
    Ok((caps, dialect(contract, scope, now)?, negatives))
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
) -> Result<Quirks, EvidenceError> {
    effective_for(&native.quirks, scope, &now).map_err(|_| EvidenceError::Ambiguous)
}

/// Every effective quirk must agree with the established generation facts of
/// the same category, unless the operator explicitly replaced that category.
pub(super) fn validate_against_facts(
    dialect: &Quirks,
    native: &ResolvedContract,
    declared: &Quirks,
    removed: &Quirks,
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
        let Some(fact) = fact else { continue };
        let category = quirk_category(&fact).ok_or(EvidenceError::Unsupported)?;
        if declared
            .iter()
            .any(|quirk| quirk_category(quirk) == Some(category))
        {
            continue;
        }
        if removed
            .iter()
            .any(|quirk| quirk_category(quirk) == Some(category))
        {
            continue;
        }
        cross_check(dialect, Some(fact))?;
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
