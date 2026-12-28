//! North protocol identities and domain resources.
use raep_types::ExtensionResourceRef;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Validation error for a North application identifier.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NorthIdentifierError;

impl fmt::Display for NorthIdentifierError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("identifier violates its grammar or length bound")
    }
}

impl std::error::Error for NorthIdentifierError {}

/// Agent identity grammar: the same canonical shape the Agents standard
/// domain validates (ASCII lowercase/digits starting the value, then
/// lowercase letters, digits, `-`, `_` or `.`; at most 128 bytes), so
/// one agent identity has one grammar across North.
fn valid_agent_id(value: &str) -> bool {
    let mut characters = value.chars();
    let starts = characters
        .next()
        .is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit());
    starts
        && value.len() <= 128
        && value.chars().all(|character| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || matches!(character, '-' | '_' | '.')
        })
}

/// Message identity grammar: bounded printable ASCII without spaces or
/// controls. RAEP execution identities (`UUIDv4` text) satisfy it, and
/// generated message identities are `UUIDv4` text as well.
fn valid_message_id(value: &str) -> bool {
    !value.is_empty()
        && value.chars().count() <= 128
        && value.chars().all(|character| character.is_ascii_graphic())
}

macro_rules! north_id {
    ($($name:ident : $valid:ident),+ $(,)?) => {
        $(
            #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
            #[serde(try_from = "String", into = "String")]
            /// A validated North application identifier.
            pub struct $name(String);

            impl $name {
                /// Maximum length in bytes.
                pub const MAX_BYTES: usize = 128;
                /// Creates a bounded identifier without normalization.
                ///
                /// # Errors
                /// Returns [`NorthIdentifierError`] for an empty, oversized
                /// or grammatically invalid value.
                pub fn new(value: impl Into<String>) -> Result<Self, NorthIdentifierError> {
                    let value = value.into();
                    if !$valid(&value) {
                        return Err(NorthIdentifierError);
                    }
                    Ok(Self(value))
                }
                /// Borrows the identifier text.
                pub fn as_str(&self) -> &str {
                    &self.0
                }
                /// Generates a fresh random identifier (`UUIDv4` text, the
                /// same mechanism RAEP uses for its own identities).
                pub fn generate() -> Self {
                    Self(uuid::Uuid::new_v4().to_string())
                }
            }
            impl TryFrom<String> for $name {
                type Error = NorthIdentifierError;
                fn try_from(value: String) -> Result<Self, Self::Error> {
                    Self::new(value)
                }
            }
            impl std::str::FromStr for $name {
                type Err = NorthIdentifierError;
                fn from_str(value: &str) -> Result<Self, Self::Err> {
                    Self::new(value)
                }
            }
            impl From<$name> for String {
                fn from(value: $name) -> Self {
                    value.0
                }
            }
            impl fmt::Display for $name {
                fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                    formatter.write_str(&self.0)
                }
            }
        )+
    };
}

north_id!(NorthAgentId: valid_agent_id, NorthMessageId: valid_message_id);

/// Public North agent projection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NorthAgent {
    /// Stable agent identity.
    pub id: NorthAgentId,
    /// Public agent name.
    pub name: String,
    /// Optional public summary.
    pub description: Option<String>,
}

/// Application resources represented by `NorthDomain`.
///
/// Extension-defined resources are not duplicated here: they travel on
/// RAEP's own `ResourceRef::Extension` path, so one representation,
/// scope and authorization applies to them.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(tag = "kind", content = "resource", rename_all = "snake_case")]
pub enum NorthResource {
    /// A North agent.
    Agent(NorthAgentId),
    /// A visible North message.
    Message(NorthMessageId),
}

/// Applicability class of a `NorthDomain` resource.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NorthResourceKind {
    /// Agent class.
    Agent,
    /// Message class.
    Message,
}

/// Target of a new RAEP session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum NorthSessionTarget {
    /// A fixed session bound to one concrete agent definition.
    Agent(NorthAgentId),
    /// An interactive workspace session authorized to select among allowed agents.
    AgentWorkspace(AgentWorkspaceScope),
    /// A service/administrative session without an agent or inference.
    Service,
    /// An extension-resource session.
    Extension(ExtensionResourceRef),
}

/// Authorized agent-selection scope for an [`NorthSessionTarget::AgentWorkspace`] session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "mode",
    content = "agents",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum AgentWorkspaceScope {
    /// Only the listed agent identities may be executed on this session.
    AllowList(std::collections::BTreeSet<NorthAgentId>),
    /// Any agent authorized for the authenticated principal may be selected.
    AllAuthorized,
}
