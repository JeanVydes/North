//! Reconcile resolved evidence with the operator declaration, property by property.

#[allow(
    clippy::wildcard_imports,
    reason = "module split keeps the parent scope explicit"
)]
use super::*;

/// Resolve the effective configuration from the selected evidence and the
/// operator declaration: explicit operator properties take precedence, omitted
/// ones keep ICR knowledge, and both omitted stays unknown.
pub(super) fn reconcile(
    selected: &Selection,
    adapter: Adapter,
    now: jiff::Timestamp,
) -> Result<(GenerationCapabilities, Quirks), ProviderError> {
    let (caps, quirks) = match &selected.origin {
        Origin::Registry {
            contract, declared, ..
        } if selected.registry_identity_applies()? => {
            let (caps, quirks, negatives) =
                projection::project(contract, &selected.scope, adapter, now)?;
            let caps = match declared
                .as_deref()
                .and_then(|value| value.capabilities.as_ref())
            {
                Some(declared_caps) => merge_caps(&caps, declared_caps, &negatives)?,
                None => caps,
            };
            let empty = Quirks::new();
            let declared_quirks = declared
                .as_ref()
                .map_or(&empty, |declared| &declared.quirks);
            let quirks = merge_quirks(quirks, declared_quirks)?;
            // Declared quirks join after the facts check inside projection, so
            // re-validate the merged set against established generation facts.
            projection::validate_against_facts(&quirks, contract, declared_quirks)?;
            (caps, quirks)
        }
        // The operator replaced the identity the contract described, so its
        // evidence no longer applies to the effective service.
        Origin::Registry { declared, .. } => custom_only(declared.as_deref())?,
        Origin::Declared(declared) => custom_only(Some(declared))?,
    };
    require_text(&caps)?;
    if quirks.iter().any(|value| !adapter.supports(value)) {
        return Err(EvidenceError::Unsupported.into());
    }
    Ok((caps, quirks))
}

/// A fully custom declaration: no ICR evidence is applicable, so every
/// required property must come from the operator.
fn custom_only(
    declared: Option<&super::evidence::Declared>,
) -> Result<(GenerationCapabilities, Quirks), EvidenceError> {
    let declared = declared.ok_or(EvidenceError::Unknown)?;
    Ok((
        declared
            .capabilities
            .clone()
            .ok_or(EvidenceError::Unknown)?,
        declared.quirks.clone(),
    ))
}

/// This host's generation profile is text I/O; a composition without established
/// text on both sides is not materializable here.
pub(super) fn require_text(caps: &GenerationCapabilities) -> Result<(), EvidenceError> {
    let modalities = caps.modalities();
    let has_text = modalities.input().contains_key(&Modality::Text)
        && modalities.output().contains(&Modality::Text);
    if has_text {
        Ok(())
    } else {
        Err(EvidenceError::Unsupported)
    }
}

/// Per-element precedence: established positives are kept, established
/// negatives refuse a declaration claiming them, and elements the evidence
/// leaves unknown may be completed by the declaration. Scalars complete
/// only from absence and dispute on differing established values.
pub(super) fn merge_caps(
    projected: &GenerationCapabilities,
    declared: &GenerationCapabilities,
    negatives: &projection::Negatives,
) -> Result<GenerationCapabilities, EvidenceError> {
    let mut caps = GenerationCapabilities::builder();
    for side in [projected, declared] {
        let modalities = side.modalities();
        let foreign = modalities
            .input()
            .keys()
            .chain(modalities.output())
            .any(|modality| *modality != Modality::Text);
        if foreign {
            return Err(EvidenceError::Unsupported);
        }
    }
    let projected_input = projected.modalities().input().get(&Modality::Text);
    let declared_input = declared.modalities().input().get(&Modality::Text);
    if let Some(limits) = projected_input.or(declared_input) {
        caps = caps.input_limits(Modality::Text, limits.clone());
    }
    let projected_out = projected.modalities().output().contains(&Modality::Text);
    let declared_out = declared.modalities().output().contains(&Modality::Text);
    if projected_out || declared_out {
        caps = caps.output(Modality::Text);
    }
    let generation = merge_set(
        projected.generation().supported(),
        declared.generation().supported(),
        &negatives.params,
    )?;
    let complete = if projected.generation().supported().is_empty() {
        declared.generation().is_complete()
    } else {
        projected.generation().is_complete()
    };
    let reasoning = merge_reasoning(projected.reasoning(), declared.reasoning(), negatives)?;
    caps = caps
        .generation(
            GenerationSupport::builder()
                .supported_parameters(generation.iter().copied())
                .complete(complete)
                .build(),
        )
        .reasoning(reasoning)
        .tool_kinds(
            merge_set(
                projected.tool_kinds(),
                declared.tool_kinds(),
                &negatives.tool_kinds,
            )?
            .iter()
            .copied(),
        )
        .features(
            merge_set(
                projected.features(),
                declared.features(),
                &negatives.features,
            )?
            .iter()
            .copied(),
        )
        .cache_mechanisms(
            merge_set(
                projected.cache_mechanisms(),
                declared.cache_mechanisms(),
                &negatives.cache,
            )?
            .iter()
            .copied(),
        );
    if let Some(value) = fill_option(projected.streaming(), declared.streaming())? {
        caps = caps.streaming(value);
    }
    if let Some(value) = fill_option(projected.max_context(), declared.max_context())? {
        caps = caps.max_context(value);
    }
    if let Some(value) = fill_option(projected.max_output(), declared.max_output())? {
        caps = caps.max_output(value);
    }
    if let Some(value) = fill_option(projected.min_output(), declared.min_output())? {
        caps = caps.min_output(value);
    }
    for mode in merge_set(
        projected.structured_output(),
        declared.structured_output(),
        &negatives.structured,
    )? {
        caps = caps.structured_output(mode);
    }
    caps.build().map_err(|_| EvidenceError::Disputed)
}

/// Reasoning merges subfield by subfield: efforts union, budget fills from
/// absence, and an established refusal of disabling disputes a declaration.
fn merge_reasoning(
    projected: &norte::Reasoning,
    declared: &norte::Reasoning,
    negatives: &projection::Negatives,
) -> Result<norte::Reasoning, EvidenceError> {
    if negatives.can_disable && declared.can_disable() {
        return Err(EvidenceError::Disputed);
    }
    let mut builder = norte::Reasoning::builder()
        .supported(projected.supported() || declared.supported())
        .can_disable(!negatives.can_disable && (projected.can_disable() || declared.can_disable()))
        .efforts(projected.efforts().union(declared.efforts()).copied())
        .supports_budget(projected.supports_budget() || declared.supports_budget());
    if let Some(level) = fill_option(projected.default_effort(), declared.default_effort())? {
        builder = builder.default_effort(level);
    }
    if let Some(budget) = fill_option(projected.max_budget(), declared.max_budget())? {
        builder = builder.max_budget(budget);
    }
    builder.build().map_err(|_| EvidenceError::Disputed)
}

/// Union per element, refusing any element the evidence establishes as
/// unsupported. Absence from the projected set alone is unknown, not refusal.
fn merge_set<T: PartialEq + Ord + Copy>(
    projected: &std::collections::BTreeSet<T>,
    declared: &std::collections::BTreeSet<T>,
    negatives: &std::collections::BTreeSet<T>,
) -> Result<std::collections::BTreeSet<T>, EvidenceError> {
    if declared.iter().any(|value| negatives.contains(value)) {
        return Err(EvidenceError::Disputed);
    }
    Ok(projected.union(declared).copied().collect())
}

fn fill_option<T: PartialEq + Copy>(
    projected: Option<T>,
    declared: Option<T>,
) -> Result<Option<T>, EvidenceError> {
    match (projected, declared) {
        (Some(value), Some(other)) if value != other => Err(EvidenceError::Disputed),
        (Some(value), _) => Ok(Some(value)),
        (None, value) => Ok(value),
    }
}

/// One quirk per semantic category: an explicitly declared quirk replaces the
/// evidenced one of the same category. Declaring the effective behavior of a
/// category is how an operator states that a deviation does not apply.
fn merge_quirks(evidenced: Quirks, declared: &Quirks) -> Result<Quirks, EvidenceError> {
    let mut effective = evidenced;
    for quirk in declared {
        let category = icr::records::quirk_category(quirk).ok_or(EvidenceError::Unsupported)?;
        effective.retain(|other| icr::records::quirk_category(other) != Some(category));
        effective.insert(quirk.clone());
    }
    Ok(effective)
}

pub(super) fn effective_route(selected: &Selection) -> Result<String, EvidenceError> {
    match &selected.origin {
        Origin::Registry {
            contract, declared, ..
        } => {
            // An explicit operator route wins even when ICR route knowledge is
            // disputed; without one, disputed evidence stays an error.
            if let Some(route) = declared
                .as_deref()
                .and_then(|declared| declared.route.clone())
            {
                return Ok(route);
            }
            known(&contract.route)?
                .cloned()
                .ok_or(EvidenceError::Unknown)
        }
        Origin::Declared(declared) => declared.route.clone().ok_or(EvidenceError::Unknown),
    }
}
