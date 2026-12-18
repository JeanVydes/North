//! What the resolved evidence declares about a generation surface.

mod declared;
mod facts;
#[cfg(test)]
mod tests;

use super::{Adapter, Negatives, ProviderError};
use declared::declared;
use facts::apply_facts;
use icr::{ResolvedContract, records::OperationFact};
use norte::{GenerationCapabilities, Reasoning};

pub(super) fn capabilities(
    native: &ResolvedContract,
    adapter: Adapter,
) -> Result<(GenerationCapabilities, Negatives), ProviderError> {
    let Some(generation) = native.generation.as_ref() else {
        return Ok((
            GenerationCapabilities::builder().build()?,
            Negatives::default(),
        ));
    };
    let (caps, params, mut negatives) = declared(generation)?;
    let reasoning = Reasoning::builder();
    let empty: std::collections::BTreeMap<String, icr::knowledge::Knowledge<OperationFact>> =
        std::collections::BTreeMap::new();
    let facts = native
        .operation_description
        .as_ref()
        .map_or(&empty, |info| &info.facts);
    let (caps, params, reasoning) = apply_facts(
        caps,
        params,
        reasoning,
        &mut negatives,
        generation,
        facts,
        adapter,
    )?;
    Ok((
        caps.generation(params.build())
            .reasoning(reasoning.build()?)
            .build()?,
        negatives,
    ))
}
