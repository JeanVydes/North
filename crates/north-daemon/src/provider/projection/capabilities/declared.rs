//! Project ICR declarations without materializing executable SDK descriptors.

use super::super::super::evidence::{EvidenceError, PartialCapabilities, PartialModalities};
use super::super::Negatives;
use icr::{
    knowledge::Knowledge,
    records::{GenerationContract, OutputSupport},
};
use norte::{Feature, Modality, ModalityLimits, SupportedParam, ToolKind};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn declared(
    generation: &GenerationContract,
    overrides: &PartialCapabilities,
) -> Result<(PartialCapabilities, Negatives), EvidenceError> {
    let mut partial = PartialCapabilities::default();
    let mut negatives = Negatives::default();
    modalities(generation, overrides, &mut partial, &mut negatives)?;
    tools(generation, overrides, &mut partial, &mut negatives)?;
    structured(generation, overrides, &mut partial, &mut negatives)?;
    limits(generation, overrides, &mut partial)?;
    Ok((partial, negatives))
}

fn modalities(
    generation: &GenerationContract,
    overrides: &PartialCapabilities,
    partial: &mut PartialCapabilities,
    negatives: &mut Negatives,
) -> Result<(), EvidenceError> {
    let input_overridden = overrides
        .modalities
        .as_ref()
        .is_some_and(|value| value.input.is_some());
    let mut input_map = BTreeMap::new();
    let mut saw_input = false;
    for modality in [
        Modality::Text,
        Modality::Image,
        Modality::Document,
        Modality::Audio,
        Modality::Video,
    ] {
        match read(generation.input.get(&modality), input_overridden)? {
            Some(true) => {
                saw_input = true;
                input_map.insert(modality, ModalityLimits::default());
            }
            Some(false) => {
                saw_input = true;
                if modality == Modality::Text {
                    negatives.text_input = true;
                }
            }
            None => {}
        }
    }
    let input = saw_input.then_some(input_map);
    let output = read(
        generation.output.get(&Modality::Text),
        overrides
            .modalities
            .as_ref()
            .is_some_and(|value| value.output.is_some()),
    )?;
    let output = match output {
        Some(true) => Some(BTreeSet::from([Modality::Text])),
        Some(false) => {
            negatives.text_output = true;
            Some(BTreeSet::new())
        }
        None => None,
    };
    if input.is_some() || output.is_some() {
        partial.modalities = Some(PartialModalities { input, output });
    }
    Ok(())
}

fn tools(
    generation: &GenerationContract,
    overrides: &PartialCapabilities,
    partial: &mut PartialCapabilities,
    negatives: &mut Negatives,
) -> Result<(), EvidenceError> {
    let calling = read(
        Some(&generation.tools.calling),
        overrides.tool_kinds.is_some(),
    )?;
    if let Some(calling) = calling {
        if *calling {
            partial.tool_kinds = Some(BTreeSet::from([ToolKind::Function]));
            add_parameter(partial, SupportedParam::Tools);
            match read(
                Some(&generation.tools.parallel_calls),
                overrides.features.is_some(),
            )? {
                Some(true) => add_feature(partial, Feature::ParallelToolCalls),
                Some(false) => {
                    negatives.features.insert(Feature::ParallelToolCalls);
                }
                None => {}
            }
        } else {
            negatives.tool_kinds.insert(ToolKind::Function);
            negatives.params.insert(SupportedParam::Tools);
        }
    }
    Ok(())
}

fn structured(
    generation: &GenerationContract,
    overrides: &PartialCapabilities,
    partial: &mut PartialCapabilities,
    negatives: &mut Negatives,
) -> Result<(), EvidenceError> {
    let override_modes = overrides.structured_output.as_ref();
    let mut supported = override_modes.cloned().unwrap_or_default();
    if override_modes.is_none() {
        for (mode, knowledge) in &generation.structured_outputs {
            match read(Some(knowledge), false)? {
                Some(OutputSupport::Supported) => {
                    supported.insert(*mode);
                }
                Some(OutputSupport::Unsupported) => {
                    negatives.structured.insert(*mode);
                }
                Some(OutputSupport::Preview) | None => {}
            }
        }
    }
    if !supported.is_empty() {
        if override_modes.is_none() {
            partial.structured_output = Some(supported);
        }
        add_parameter(partial, SupportedParam::StructuredOutput);
    }
    Ok(())
}

fn limits(
    generation: &GenerationContract,
    overrides: &PartialCapabilities,
    partial: &mut PartialCapabilities,
) -> Result<(), EvidenceError> {
    if overrides.max_context.is_none()
        && let Some(limit) = read(Some(&generation.limits.context_window), false)?.copied()
    {
        partial.max_context = Some(limit.get());
    }
    let max_output = match overrides.max_output {
        Some(limit) => Some(limit),
        None => read(Some(&generation.limits.max_output_tokens), false)?.map(|limit| limit.get()),
    };
    if let Some(limit) = max_output {
        if overrides.max_output.is_none() {
            partial.max_output = Some(limit);
        }
        add_parameter(partial, SupportedParam::MaxOutputTokens);
    }
    Ok(())
}

fn read<T>(value: Option<&Knowledge<T>>, overridden: bool) -> Result<Option<&T>, EvidenceError> {
    match value {
        Some(Knowledge::Established(claim)) => Ok(Some(claim.value())),
        Some(Knowledge::Unknown) | None => Ok(None),
        Some(Knowledge::Disputed(_)) if overridden => Ok(None),
        Some(Knowledge::Disputed(_)) => Err(EvidenceError::Disputed),
    }
}

fn add_parameter(partial: &mut PartialCapabilities, parameter: SupportedParam) {
    let generation = partial.generation.get_or_insert_default();
    generation
        .supported
        .get_or_insert_default()
        .insert(parameter);
}

fn add_feature(partial: &mut PartialCapabilities, feature: Feature) {
    partial.features.get_or_insert_default().insert(feature);
}
