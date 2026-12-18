//! Project confirmed generation facts onto the existing executable SDK types.

use super::{
    ProviderError,
    evidence::{EvidenceError, Selection, established, known},
    wire::Adapter,
};
use icr::{
    knowledge::Knowledge,
    records::{OperationFact, OutputSupport, effective_for, quirk_category},
};
use jiff::Timestamp;
use norte::{
    Feature, GenerationCapabilities, GenerationSupport, Modality, Reasoning, SupportedParam,
    ToolKind,
    http::{Quirk, Quirks},
};

pub(super) fn project(
    selected: &Selection,
    adapter: Adapter,
    now: Timestamp,
) -> Result<(GenerationCapabilities, Quirks), ProviderError> {
    let native = &selected.contract;
    let generation = native.generation.as_ref().ok_or(EvidenceError::Unknown)?;
    // Keep claims and executable deviations separate: an actual dialect fact
    // may already be a guaranteed part of this wire or need a native SDK option.
    let mut dialect = effective_for(&native.quirks, &selected.scope, &now)
        .map_err(|_| EvidenceError::Ambiguous)?;
    merge(
        &mut dialect,
        Some(Quirk::StreamFraming(*established(
            &generation.streaming.framing,
        )?)),
    )?;
    merge(
        &mut dialect,
        Some(Quirk::StreamTermination(*established(
            &generation.streaming.termination,
        )?)),
    )?;
    merge(
        &mut dialect,
        known(&generation.streaming.usage)?
            .copied()
            .map(Quirk::StreamUsageMode),
    )?;
    merge(
        &mut dialect,
        known(&generation.reasoning.format)?
            .cloned()
            .map(Quirk::ReasoningFormat),
    )?;
    merge(
        &mut dialect,
        known(&generation.reasoning.replay)?
            .copied()
            .map(Quirk::ReasoningReplay),
    )?;
    merge(
        &mut dialect,
        known(&generation.reasoning.control)?
            .cloned()
            .map(Quirk::ThinkingControl),
    )?;
    merge(
        &mut dialect,
        known(&generation.tools.arguments)?
            .copied()
            .map(Quirk::ToolCallArgumentsFormat),
    )?;
    if dialect
        .iter()
        .any(|value| value.is_host() || !adapter.supports(value))
    {
        return Err(EvidenceError::Unsupported.into());
    }

    let info = native
        .operation_description
        .as_ref()
        .ok_or(EvidenceError::Unknown)?;
    let mut caps = GenerationCapabilities::builder();
    let mut params = GenerationSupport::builder();
    let mut reasoning = Reasoning::builder();
    // This composition exposes text I/O only. Other modalities are not negated
    // facts; they simply are not granted by this host's generation profile.
    for modalities in [&generation.input, &generation.output] {
        if !*established(
            modalities
                .get(&Modality::Text)
                .ok_or(EvidenceError::Unknown)?,
        )? {
            return Err(EvidenceError::Unsupported.into());
        }
    }
    caps = caps.input(Modality::Text).output(Modality::Text);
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
    for assertion in info.facts.values() {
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
            OperationFact::MinOutputTokens { .. } => {
                // This SDK revision cannot enforce even a minimum of one for an explicitly
                // supplied cap. Never pass an invalid supplied value on this evidence.
                if !matches!(generation.limits.max_output_tokens, Knowledge::Unknown) {
                    return Err(EvidenceError::Unsupported.into());
                }
            }
            _ => {}
        }
    }
    Ok((
        caps.generation(params.build())
            .reasoning(reasoning.build()?)
            .build()?,
        dialect,
    ))
}

fn merge(options: &mut Quirks, value: Option<Quirk>) -> Result<(), EvidenceError> {
    let Some(value) = value else { return Ok(()) };
    let category = quirk_category(&value).ok_or(EvidenceError::Unsupported)?;
    if options
        .iter()
        .any(|other| quirk_category(other) == Some(category) && other != &value)
    {
        return Err(EvidenceError::Disputed);
    }
    options.insert(value);
    Ok(())
}
