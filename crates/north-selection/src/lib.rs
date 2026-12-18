//! Shared wire contract for per-execution inference selection.
//!
//! The daemon and the CLI are kept isolated from each other by the
//! dependency graph, so the content name and payload both sides exchange
//! live here and nowhere else. Transporting the part is RAEP's generic
//! extension-content mechanism; interpreting the alias is North's.

use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

/// Public name of the inference selection extension content part.
pub const EXTENSION: &str = "north.inference";

/// A local alias for one installed binding.
///
/// It names an entry in the host's binding table. It is not an authority
/// scope and not a provider model identity: selecting an alias grants
/// nothing, and the host still resolves and authorizes the effective model.
/// The representation is validated once, at construction or deserialization,
/// and the same type travels from configuration and the CLI to the daemon.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct BindingAlias(String);

/// A binding alias was empty, too long or contained whitespace or controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidAlias;

impl fmt::Display for InvalidAlias {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid binding alias")
    }
}

impl std::error::Error for InvalidAlias {}

impl BindingAlias {
    /// Longest accepted alias, matching the host identity bound.
    pub const MAX_BYTES: usize = 256;

    /// Validates an operator-provided alias without normalizing it.
    ///
    /// # Errors
    /// Returns [`InvalidAlias`] when the value is empty, exceeds
    /// [`Self::MAX_BYTES`], or contains whitespace or control characters.
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidAlias> {
        let value = value.into();
        if value.is_empty()
            || value.len() > Self::MAX_BYTES
            || value.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(InvalidAlias);
        }
        Ok(Self(value))
    }

    /// Borrows the validated representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for BindingAlias {
    type Err = InvalidAlias;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl<'de> Deserialize<'de> for BindingAlias {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for BindingAlias {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for BindingAlias {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("BindingAlias").field(&self.0).finish()
    }
}

/// Requested binding alias. It selects among installed bindings and grants
/// nothing: the host resolves and authorizes the effective model.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    /// Installed binding alias requested for this execution.
    pub binding: BindingAlias,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_are_bounded_and_free_of_whitespace_or_controls() {
        assert!(BindingAlias::new("fast").is_ok());
        assert!(BindingAlias::new("a".repeat(BindingAlias::MAX_BYTES)).is_ok());
        for invalid in [
            String::new(),
            "a".repeat(BindingAlias::MAX_BYTES + 1),
            "with space".into(),
            "line\nbreak".into(),
            "tab\there".into(),
        ] {
            assert!(BindingAlias::new(invalid).is_err());
        }
        let selection: Selection =
            serde_json::from_str(r#"{"binding":"fast"}"#).expect("selection");
        assert_eq!(selection.binding.as_str(), "fast");
        assert!(serde_json::from_str::<Selection>(r#"{"binding":""}"#).is_err());
    }
}
