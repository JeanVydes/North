//! Shared wire contract for per-execution inference selection.
//!
//! The daemon and the CLI are kept isolated from each other by the
//! dependency graph, so the content name and payload both sides exchange
//! live here and nowhere else. Transporting the part is RAEP's generic
//! extension-content mechanism; interpreting the alias is North's.

use serde::{Deserialize, Serialize};

/// Public name of the inference selection extension content part.
pub const EXTENSION: &str = "north.inference";

/// Requested binding alias. It selects among installed bindings and grants
/// nothing: the host resolves and authorizes the effective model.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    /// Installed binding alias requested for this execution.
    pub binding: String,
}
