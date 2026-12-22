//! Reconcile resolved evidence with the operator declaration, property by property.

use super::evidence::PartialCapabilities;
use super::projection::Negatives;
use super::{
    Adapter, EvidenceError, GenerationCapabilities, Modality, Origin, ProviderError, Quirks,
    Selection, known, projection,
};

mod capabilities;
pub(super) use capabilities::merge_caps;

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
        } if selected.registry_identity_applies() => {
            let (caps, quirks, negatives) = projection::project(
                contract,
                &selected.scope,
                adapter,
                now,
                declared
                    .as_deref()
                    .and_then(|value| value.capabilities.as_ref()),
                declared.as_deref().and_then(|value| value.quirks.as_ref()),
            )?;
            let caps = merge_caps(
                &caps,
                declared
                    .as_deref()
                    .and_then(|value| value.capabilities.as_ref()),
                &negatives,
            )?;
            (caps, quirks)
        }
        Origin::Registry { declared, .. } => custom_only(declared.as_deref())?,
        Origin::Declared(declared) => custom_only(Some(declared))?,
    };
    require_text(&caps)?;
    if quirks.iter().any(|value| !adapter.supports(value)) {
        return Err(EvidenceError::Unsupported.into());
    }
    Ok((caps, quirks))
}

fn custom_only(
    declared: Option<&super::evidence::Declared>,
) -> Result<(GenerationCapabilities, Quirks), EvidenceError> {
    let declared = declared.ok_or(EvidenceError::Unknown)?;
    let partial = declared
        .capabilities
        .as_ref()
        .ok_or(EvidenceError::Unknown)?;
    let quirks = projection::custom_quirks(declared.quirks.as_ref())?;
    Ok((
        merge_caps(
            &PartialCapabilities::default(),
            Some(partial),
            &Negatives::default(),
        )?,
        quirks,
    ))
}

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

pub(super) fn effective_route(selected: &Selection) -> Result<String, EvidenceError> {
    match &selected.origin {
        Origin::Registry {
            contract, declared, ..
        } => {
            let declared_route = declared.as_deref().and_then(|value| value.route.clone());
            if let Some(route) = declared_route {
                return Ok(route);
            }
            if !selected.registry_identity_applies() {
                return Err(EvidenceError::Unknown);
            }
            known(&contract.route)?
                .cloned()
                .ok_or(EvidenceError::Unknown)
        }
        Origin::Declared(declared) => declared.route.clone().ok_or(EvidenceError::Unknown),
    }
}
