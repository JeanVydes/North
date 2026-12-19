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

impl Selection {
    /// Encodes this selection as the shared RAEP extension content.
    ///
    /// # Errors
    /// Returns an error if the fixed extension name or typed payload cannot be encoded.
    pub fn extension_content(&self) -> Result<raep_types::ExtensionContent, SelectionContentError> {
        let name = raep_types::ExtensionName::new(EXTENSION)
            .map_err(SelectionContentError::InvalidName)?;
        raep_types::ExtensionContent::from_typed(name, self).map_err(SelectionContentError::Payload)
    }

    /// Decodes the shared RAEP extension content as a binding selection.
    ///
    /// # Errors
    /// Returns an error if the extension name differs or its payload is malformed.
    pub fn from_extension_content(
        content: &raep_types::ExtensionContent,
    ) -> Result<Self, SelectionContentError> {
        if content.name.as_str() != EXTENSION {
            return Err(SelectionContentError::UnexpectedName);
        }
        content
            .decode_typed()
            .map_err(SelectionContentError::Payload)
    }
}

/// Failure to encode or decode the shared binding-selection extension.
#[derive(Debug, thiserror::Error)]
pub enum SelectionContentError {
    /// The fixed extension name violates RAEP's identifier grammar.
    #[error("invalid binding-selection extension name")]
    InvalidName(#[source] raep_types::IdentifierError),
    /// The extension payload does not match the typed selection contract.
    #[error("invalid binding-selection payload")]
    Payload(#[source] serde_json::Error),
    /// The content belongs to a different extension.
    #[error("unexpected extension name")]
    UnexpectedName,
}
