//! Reconcile resolved evidence with the operator declaration, property by property.

#[allow(
    clippy::wildcard_imports,
    reason = "module split keeps the parent scope explicit"
)]
use super::*;

mod capabilities;
pub(super) use capabilities::{build_partial, merge_caps};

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
                .and_then(|declared| declared.quirks.as_ref())
                .unwrap_or(&empty);
            let removed_quirks = declared
                .as_ref()
                .and_then(|declared| declared.removed_quirks.as_ref())
                .unwrap_or(&empty);
            let quirks = merge_quirks(quirks, declared_quirks, removed_quirks)?;
            projection::validate_against_facts(&quirks, contract, declared_quirks, removed_quirks)?;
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
    let quirks = merge_quirks(
        Quirks::new(),
        declared.quirks.as_ref().unwrap_or(&Quirks::new()),
        declared.removed_quirks.as_ref().unwrap_or(&Quirks::new()),
    )?;
    Ok((build_partial(partial)?, quirks))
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

fn merge_quirks(
    evidenced: Quirks,
    declared: &Quirks,
    removed: &Quirks,
) -> Result<Quirks, EvidenceError> {
    let mut effective = evidenced;
    for quirk in removed {
        let category = icr::records::quirk_category(quirk).ok_or(EvidenceError::Unsupported)?;
        effective.retain(|other| icr::records::quirk_category(other) != Some(category));
    }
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
