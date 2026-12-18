//! Reconcile partial capability declarations with projected SDK capabilities.

use super::super::evidence::{EvidenceError, PartialCapabilities};
use super::super::projection;
use norte::{
    CacheMechanism, Feature, GenerationCapabilities, GenerationSupport, Modality, ReasoningEffort,
    StructuredOutputMode, ToolKind,
};
use std::collections::BTreeSet;

pub(crate) fn merge_caps(
    projected: &GenerationCapabilities,
    declared: &PartialCapabilities,
    negatives: &projection::Negatives,
) -> Result<GenerationCapabilities, EvidenceError> {
    let mut builder = GenerationCapabilities::builder();
    merge_modalities(&mut builder, projected, declared);
    merge_generation(&mut builder, projected, declared);
    merge_reasoning(&mut builder, projected, declared)?;
    merge_collections(&mut builder, projected, declared);
    merge_scalars(&mut builder, projected, declared);
    merge_scalars(&mut builder, projected, declared);
    let _ = negatives;
    builder.build().map_err(|_| EvidenceError::Disputed)
}

fn merge_modalities(
    builder: &mut norte::GenerationCapabilitiesBuilder,
    projected: &GenerationCapabilities,
    declared: &PartialCapabilities,
) {
    let input = declared.modalities.as_ref().and_then(|value| value.input);
    let input_present =
        input.unwrap_or_else(|| projected.modalities().input().contains_key(&Modality::Text));
    if input_present {
        let limits = declared
            .modalities
            .as_ref()
            .and_then(|value| value.input_limits.as_ref())
            .cloned()
            .or_else(|| projected.modalities().input().get(&Modality::Text).cloned());
        if let Some(limits) = limits {
            *builder = std::mem::take(builder).input_limits(Modality::Text, limits);
        } else {
            *builder = std::mem::take(builder).input(Modality::Text);
        }
    }
    let output = declared.modalities.as_ref().and_then(|value| value.output);
    let output_present =
        output.unwrap_or_else(|| projected.modalities().output().contains(&Modality::Text));
    if output_present {
        *builder = std::mem::take(builder).output(Modality::Text);
    }
}

fn merge_generation(
    builder: &mut norte::GenerationCapabilitiesBuilder,
    projected: &GenerationCapabilities,
    declared: &PartialCapabilities,
) {
    let projected_support = projected.generation();
    let mut support = GenerationSupport::builder();
    if let Some(partial) = &declared.generation {
        let supported: BTreeSet<norte::SupportedParam> = partial.supported.as_ref().map_or_else(
            || projected_support.supported().iter().copied().collect(),
            |value| value.iter().copied().collect(),
        );
        support = support.supported_parameters(supported);
        support = support.complete(partial.complete.unwrap_or(projected_support.is_complete()));
    } else {
        support = support
            .supported_parameters(projected_support.supported().iter().copied())
            .complete(projected_support.is_complete());
    }
    *builder = std::mem::take(builder).generation(support.build());
}

fn merge_reasoning(
    builder: &mut norte::GenerationCapabilitiesBuilder,
    projected: &GenerationCapabilities,
    declared: &PartialCapabilities,
) -> Result<(), EvidenceError> {
    let projected_reasoning = projected.reasoning();
    let partial = declared.reasoning.as_ref();
    let mut reasoning = norte::Reasoning::builder();
    reasoning = reasoning.supported(
        partial
            .and_then(|value| value.supported)
            .unwrap_or(projected_reasoning.supported()),
    );
    reasoning = reasoning.can_disable(
        partial
            .and_then(|value| value.can_disable)
            .unwrap_or(projected_reasoning.can_disable()),
    );
    let efforts: BTreeSet<ReasoningEffort> = partial
        .and_then(|value| value.efforts.as_ref())
        .map_or_else(
            || projected_reasoning.efforts().iter().copied().collect(),
            |value| value.iter().copied().collect(),
        );
    reasoning = reasoning.efforts(efforts);
    if let Some(level) = partial
        .and_then(|value| value.default_effort)
        .or(projected_reasoning.default_effort())
    {
        reasoning = reasoning.default_effort(level);
    }
    reasoning = reasoning.supports_budget(
        partial
            .and_then(|value| value.supports_budget)
            .unwrap_or(projected_reasoning.supports_budget()),
    );
    if let Some(budget) = partial
        .and_then(|value| value.max_budget)
        .or(projected_reasoning.max_budget())
    {
        reasoning = reasoning.max_budget(budget);
    }
    *builder =
        std::mem::take(builder).reasoning(reasoning.build().map_err(|_| EvidenceError::Disputed)?);
    Ok(())
}

fn merge_collections(
    builder: &mut norte::GenerationCapabilitiesBuilder,
    projected: &GenerationCapabilities,
    declared: &PartialCapabilities,
) {
    let kinds: BTreeSet<ToolKind> = declared.tool_kinds.as_ref().map_or_else(
        || projected.tool_kinds().iter().copied().collect(),
        |value| value.iter().copied().collect(),
    );
    *builder = std::mem::take(builder).tool_kinds(kinds);
    let features: BTreeSet<Feature> = declared.features.as_ref().map_or_else(
        || projected.features().iter().copied().collect(),
        |value| value.iter().copied().collect(),
    );
    *builder = std::mem::take(builder).features(features);
    let modes: BTreeSet<StructuredOutputMode> = declared.structured_output.as_ref().map_or_else(
        || projected.structured_output().iter().copied().collect(),
        |value| value.iter().copied().collect(),
    );
    for mode in modes {
        *builder = std::mem::take(builder).structured_output(mode);
    }
    let mechanisms: BTreeSet<CacheMechanism> = declared.cache.as_ref().map_or_else(
        || projected.cache_mechanisms().iter().copied().collect(),
        |value| value.iter().copied().collect(),
    );
    *builder = std::mem::take(builder).cache_mechanisms(mechanisms);
}

fn merge_scalars(
    builder: &mut norte::GenerationCapabilitiesBuilder,
    projected: &GenerationCapabilities,
    declared: &PartialCapabilities,
) {
    if let Some(value) = declared.streaming.or(projected.streaming()) {
        *builder = std::mem::take(builder).streaming(value);
    }
    if let Some(value) = declared.max_context.or(projected.max_context()) {
        *builder = std::mem::take(builder).max_context(value);
    }
    if let Some(value) = declared.max_output.or(projected.max_output()) {
        *builder = std::mem::take(builder).max_output(value);
    }
    if let Some(value) = declared.min_output.or(projected.min_output()) {
        *builder = std::mem::take(builder).min_output(value);
    }
}

pub(crate) fn build_partial(
    declared: &PartialCapabilities,
) -> Result<GenerationCapabilities, EvidenceError> {
    let mut builder = GenerationCapabilities::builder();
    if let Some(modalities) = &declared.modalities {
        if modalities.input == Some(true) {
            if let Some(limits) = &modalities.input_limits {
                builder = builder.input_limits(Modality::Text, limits.clone());
            } else {
                builder = builder.input(Modality::Text);
            }
        } else if modalities.input_limits.is_some() {
            return Err(EvidenceError::Unsupported);
        }
        if modalities.output == Some(true) {
            builder = builder.output(Modality::Text);
        }
    }
    if let Some(generation) = &declared.generation {
        let mut support = GenerationSupport::builder();
        if let Some(parameters) = &generation.supported {
            support = support.supported_parameters(parameters.iter().copied());
        }
        if let Some(complete) = generation.complete {
            support = support.complete(complete);
        }
        builder = builder.generation(support.build());
    }
    if let Some(reasoning) = &declared.reasoning {
        let mut support = norte::Reasoning::builder();
        if let Some(value) = reasoning.supported {
            support = support.supported(value);
        }
        if let Some(value) = reasoning.can_disable {
            support = support.can_disable(value);
        }
        if let Some(levels) = &reasoning.efforts {
            support = support.efforts(levels.iter().copied());
        }
        if let Some(level) = reasoning.default_effort {
            support = support.default_effort(level);
        }
        if let Some(value) = reasoning.supports_budget {
            support = support.supports_budget(value);
        }
        if let Some(value) = reasoning.max_budget {
            support = support.max_budget(value);
        }
        builder = builder.reasoning(support.build().map_err(|_| EvidenceError::Disputed)?);
    }
    if let Some(kinds) = &declared.tool_kinds {
        builder = builder.tool_kinds(kinds.iter().copied());
    }
    if let Some(features) = &declared.features {
        builder = builder.features(features.iter().copied());
    }
    if let Some(value) = declared.streaming {
        builder = builder.streaming(value);
    }
    if let Some(modes) = &declared.structured_output {
        for mode in modes {
            builder = builder.structured_output(*mode);
        }
    }
    if let Some(mechanisms) = &declared.cache {
        builder = builder.cache_mechanisms(mechanisms.iter().copied());
    }
    if let Some(value) = declared.max_context {
        builder = builder.max_context(value);
    }
    if let Some(value) = declared.max_output {
        builder = builder.max_output(value);
    }
    if let Some(value) = declared.min_output {
        builder = builder.min_output(value);
    }
    builder.build().map_err(|_| EvidenceError::Disputed)
}
