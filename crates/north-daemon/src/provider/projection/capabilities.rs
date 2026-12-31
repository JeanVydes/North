//! Collect partial capability knowledge before operator reconciliation.

mod declared;
mod facts;
mod facts_policy;

use super::{Adapter, Negatives, ProviderError};
use declared::declared;
use facts::apply_facts;
use icr::ResolvedContract;

#[cfg(test)]
#[path = "../../../tests/private/capability_projection.rs"]
mod tests;

pub(super) fn capabilities(
    contract: &ResolvedContract,
    adapter: Adapter,
    overrides: &super::super::evidence::PartialCapabilities,
) -> Result<(super::super::evidence::PartialCapabilities, Negatives), ProviderError> {
    let (mut partial, mut negatives) = match contract.generation.as_ref() {
        Some(generation) => declared(generation, overrides)?,
        None => (
            super::super::evidence::PartialCapabilities::default(),
            Negatives::default(),
        ),
    };
    if let Some(operation) = contract.operation_description.as_ref() {
        apply_facts(
            &mut partial,
            &mut negatives,
            &operation.facts,
            adapter,
            overrides,
        )?;
    }
    Ok((partial, negatives))
}
