//! ICR properties projected before operation facts.

use super::super::super::evidence::{EvidenceError, known};
use super::super::Negatives;
use icr::records::OutputSupport;
use norte::{
    Feature, GenerationCapabilities, GenerationCapabilitiesBuilder, GenerationSupport,
    GenerationSupportBuilder, Modality, SupportedParam, ToolKind,
};

/// What the resolved evidence declares about this surface, before operation facts.
pub(super) fn declared(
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
                Some(&false) => {
                    if side == 0 {
                        negatives.text_input = true;
                    } else {
                        negatives.text_output = true;
                    }
                    false
                }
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
