//! The inference selection a client carries inside generic `RAEP` operation
//! content. `RAEP` transports the part; only this composition interprets it.

use serde::Deserialize;

/// Public name of the inference selection content part.
pub(super) const EXTENSION: &str = "north.inference";

/// Requested binding alias. It selects among installed bindings and grants
/// nothing: the host resolves and authorizes the effective model.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Selection {
    pub(super) binding: String,
}
