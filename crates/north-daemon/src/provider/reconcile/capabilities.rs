//! Reconcile partial capability knowledge and materialize the SDK descriptor once.

use super::super::{
    evidence::{EvidenceError, PartialCapabilities, PartialGeneration, PartialModalities},
    projection::Negatives,
};
use norte::{GenerationCapabilities, GenerationSupport, Modality, Reasoning, SupportedParam};
use std::collections::BTreeSet;

pub(crate) fn merge_caps(
    evidence: &PartialCapabilities,
    declared: Option<&PartialCapabilities>,
    negatives: &Negatives,
) -> Result<GenerationCapabilities, EvidenceError> {
    let mut builder = GenerationCapabilities::builder();
    modalities(
        &mut builder,
        evidence.modalities.as_ref(),
        declared,
        negatives,
    )?;
    generation(
        &mut builder,
        evidence.generation.as_ref(),
        declared,
        negatives,
    )?;
    reasoning(
        &mut builder,
        evidence.reasoning.as_ref(),
        declared,
        negatives,
    )?;
    collections(&mut builder, evidence, declared, negatives)?;
    scalars(&mut builder, evidence, declared);
    builder.build().map_err(|_| EvidenceError::Disputed)
}

fn modalities(
    builder: &mut norte::GenerationCapabilitiesBuilder,
    evidence: Option<&PartialModalities>,
    declared: Option<&PartialCapabilities>,
    negatives: &Negatives,
) -> Result<(), EvidenceError> {
    let override_modalities = declared.and_then(|value| value.modalities.as_ref());
    let input: std::collections::BTreeMap<Modality, norte::ModalityLimits> = override_modalities
        .and_then(|value| value.input.as_ref())
        .or_else(|| evidence.and_then(|value| value.input.as_ref()))
        .cloned()
        .unwrap_or_default();
    if override_modalities
        .and_then(|value| value.input.as_ref())
        .is_none()
        && negatives.text_input
        && input.contains_key(&Modality::Text)
    {
        return Err(EvidenceError::Disputed);
    }
    if input
        .keys()
        .any(|value| !matches!(value, Modality::Text | Modality::Image | Modality::Document))
    {
        return Err(EvidenceError::Unsupported);
    }
    for (modality, limits) in &input {
        *builder = std::mem::take(builder).input_limits(*modality, limits.clone());
    }
    let output: BTreeSet<Modality> = override_modalities
        .and_then(|value| value.output.as_ref())
        .or_else(|| evidence.and_then(|value| value.output.as_ref()))
        .cloned()
        .unwrap_or_default();
    if override_modalities
        .and_then(|value| value.output.as_ref())
        .is_none()
        && negatives.text_output
        && output.contains(&Modality::Text)
    {
        return Err(EvidenceError::Disputed);
    }
    if output.iter().any(|value| *value != Modality::Text) {
        return Err(EvidenceError::Unsupported);
    }
    if output.contains(&Modality::Text) {
        *builder = std::mem::take(builder).output(Modality::Text);
    }
    Ok(())
}

fn generation(
    builder: &mut norte::GenerationCapabilitiesBuilder,
    evidence: Option<&PartialGeneration>,
    declared: Option<&PartialCapabilities>,
    negatives: &Negatives,
) -> Result<(), EvidenceError> {
    let override_generation = declared.and_then(|value| value.generation.as_ref());
    let supported = override_generation
        .and_then(|value| value.supported.as_ref())
        .or_else(|| evidence.and_then(|value| value.supported.as_ref()));
    let supported: BTreeSet<SupportedParam> = supported.cloned().unwrap_or_default();
    if override_generation
        .and_then(|value| value.supported.as_ref())
        .is_none()
        && supported
            .iter()
            .any(|value| negatives.params.contains(value))
    {
        return Err(EvidenceError::Disputed);
    }
    let complete = override_generation
        .and_then(|value| value.complete)
        .or_else(|| evidence.and_then(|value| value.complete))
        .unwrap_or(false);
    *builder = std::mem::take(builder).generation(
        GenerationSupport::builder()
            .supported_parameters(supported)
            .complete(complete)
            .build(),
    );
    Ok(())
}

fn reasoning(
    builder: &mut norte::GenerationCapabilitiesBuilder,
    evidence: Option<&super::super::evidence::PartialReasoning>,
    declared: Option<&PartialCapabilities>,
    negatives: &Negatives,
) -> Result<(), EvidenceError> {
    let override_reasoning = declared.and_then(|value| value.reasoning.as_ref());
    let effective = |select: fn(&super::super::evidence::PartialReasoning) -> Option<bool>,
                     evidence_value: bool| {
        override_reasoning
            .and_then(select)
            .or_else(|| evidence.and_then(select))
            .unwrap_or(evidence_value)
    };
    let supported = effective(|value| value.supported, false);
    let can_disable = effective(|value| value.can_disable, false);
    if can_disable
        && negatives.can_disable
        && override_reasoning.and_then(|v| v.can_disable).is_none()
    {
        return Err(EvidenceError::Disputed);
    }
    let efforts = override_reasoning
        .and_then(|value| value.efforts.as_ref())
        .or_else(|| evidence.and_then(|value| value.efforts.as_ref()))
        .cloned()
        .unwrap_or_default();
    let default_effort = override_reasoning
        .and_then(|value| value.default_effort)
        .or_else(|| evidence.and_then(|value| value.default_effort));
    let supports_budget = override_reasoning
        .and_then(|value| value.supports_budget)
        .or_else(|| evidence.and_then(|value| value.supports_budget))
        .unwrap_or(false);
    let max_budget = override_reasoning
        .and_then(|value| value.max_budget)
        .or_else(|| evidence.and_then(|value| value.max_budget));
    let mut descriptor = Reasoning::builder()
        .supported(supported)
        .can_disable(can_disable)
        .efforts(efforts);
    if let Some(value) = default_effort {
        descriptor = descriptor.default_effort(value);
    }
    descriptor = descriptor.supports_budget(supports_budget);
    if let Some(value) = max_budget {
        descriptor = descriptor.max_budget(value);
    }
    *builder =
        std::mem::take(builder).reasoning(descriptor.build().map_err(|_| EvidenceError::Disputed)?);
    Ok(())
}

fn collections(
    builder: &mut norte::GenerationCapabilitiesBuilder,
    evidence: &PartialCapabilities,
    declared: Option<&PartialCapabilities>,
    negatives: &Negatives,
) -> Result<(), EvidenceError> {
    let kinds = declared
        .and_then(|value| value.tool_kinds.as_ref())
        .or(evidence.tool_kinds.as_ref())
        .cloned()
        .unwrap_or_default();
    if declared
        .and_then(|value| value.tool_kinds.as_ref())
        .is_none()
        && kinds
            .iter()
            .any(|value| negatives.tool_kinds.contains(value))
    {
        return Err(EvidenceError::Disputed);
    }
    *builder = std::mem::take(builder).tool_kinds(kinds);
    let features = declared
        .and_then(|value| value.features.as_ref())
        .or(evidence.features.as_ref())
        .cloned()
        .unwrap_or_default();
    if declared.and_then(|value| value.features.as_ref()).is_none()
        && features
            .iter()
            .any(|value| negatives.features.contains(value))
    {
        return Err(EvidenceError::Disputed);
    }
    *builder = std::mem::take(builder).features(features);
    let modes = declared
        .and_then(|value| value.structured_output.as_ref())
        .or(evidence.structured_output.as_ref())
        .cloned()
        .unwrap_or_default();
    if declared
        .and_then(|value| value.structured_output.as_ref())
        .is_none()
        && modes
            .iter()
            .any(|value| negatives.structured.contains(value))
    {
        return Err(EvidenceError::Disputed);
    }
    for mode in modes {
        *builder = std::mem::take(builder).structured_output(mode);
    }
    let cache = declared
        .and_then(|value| value.cache.as_ref())
        .or(evidence.cache.as_ref())
        .cloned()
        .unwrap_or_default();
    if declared.and_then(|value| value.cache.as_ref()).is_none()
        && cache.iter().any(|value| negatives.cache.contains(value))
    {
        return Err(EvidenceError::Disputed);
    }
    *builder = std::mem::take(builder).cache_mechanisms(cache);
    Ok(())
}

fn scalars(
    builder: &mut norte::GenerationCapabilitiesBuilder,
    evidence: &PartialCapabilities,
    declared: Option<&PartialCapabilities>,
) {
    if let Some(value) = declared
        .and_then(|value| value.streaming)
        .or(evidence.streaming)
    {
        *builder = std::mem::take(builder).streaming(value);
    }
    if let Some(value) = declared
        .and_then(|value| value.max_context)
        .or(evidence.max_context)
    {
        *builder = std::mem::take(builder).max_context(value);
    }
    if let Some(value) = declared
        .and_then(|value| value.max_input)
        .or(evidence.max_input)
    {
        *builder = std::mem::take(builder).max_input(value);
    }
    if let Some(value) = declared
        .and_then(|value| value.max_output)
        .or(evidence.max_output)
    {
        *builder = std::mem::take(builder).max_output(value);
    }
    if let Some(value) = declared
        .and_then(|value| value.min_output)
        .or(evidence.min_output)
    {
        *builder = std::mem::take(builder).min_output(value);
    }
    if let Some(value) = declared
        .and_then(|value| value.max_cache_breakpoints)
        .or(evidence.max_cache_breakpoints)
    {
        *builder = std::mem::take(builder).max_cache_breakpoints(value);
    }
}
