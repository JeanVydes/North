//! Validated agent identities and descriptive values.

use crate::error::InvalidAgentValue;

/// Stable identity of one agent definition.
///
/// This is the North domain's canonical agent identity (`NorthAgentId`),
/// shared with discovery and session targets so no second agent identity
/// exists in the ecosystem.
pub use north_domain::NorthAgentId as AgentId;

/// Human-readable agent name.
#[derive(Clone, PartialEq, Eq)]
pub struct AgentName(String);

/// Optional longer agent description.
#[derive(Clone, PartialEq, Eq)]
pub struct AgentDescription(String);

fn bounded(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.trim().is_empty()
}

impl AgentName {
    /// Longest accepted name in bytes.
    pub const MAX_BYTES: usize = 256;

    /// Validates a descriptive name without trimming it.
    ///
    /// # Errors
    /// Returns [`InvalidAgentValue::Name`] when the value is empty, only
    /// whitespace, longer than [`Self::MAX_BYTES`], or contains a control
    /// character.
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidAgentValue> {
        let value = value.into();
        if !bounded(&value, Self::MAX_BYTES) || value.chars().any(char::is_control) {
            return Err(InvalidAgentValue::Name);
        }
        Ok(Self(value))
    }

    /// Borrows the exact validated name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AgentDescription {
    /// Longest accepted description in bytes.
    pub const MAX_BYTES: usize = 4096;

    /// Validates a description without normalizing it.
    ///
    /// Line breaks and tabs are accepted; other control characters and NUL
    /// are rejected.
    ///
    /// # Errors
    /// Returns [`InvalidAgentValue::Description`] when the value is empty,
    /// only whitespace, longer than [`Self::MAX_BYTES`], or contains a
    /// forbidden control character.
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidAgentValue> {
        let value = value.into();
        let forbidden = value
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\t'));
        if !bounded(&value, Self::MAX_BYTES) || forbidden {
            return Err(InvalidAgentValue::Description);
        }
        Ok(Self(value))
    }

    /// Borrows the exact validated description.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
