//! North protocol identities and domain resources.
use raep_types::ExtensionName;
use raep_types::ExtensionResourceRef;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Validation error for a North application identifier.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NorthIdentifierError;

impl fmt::Display for NorthIdentifierError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("identifier must be 1..=128 characters")
    }
}

impl std::error::Error for NorthIdentifierError {}

macro_rules! north_id {
    ($($name:ident),+ $(,)?) => {
        $(
            #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
            #[serde(try_from = "String", into = "String")]
            /// A validated North application identifier.
            pub struct $name(String);

            impl $name {
                /// Creates a bounded identifier without normalization.
                ///
                /// # Errors
                /// Returns [`NorthIdentifierError`] for an empty or oversized value.
                pub fn new(value: impl Into<String>) -> Result<Self, NorthIdentifierError> {
                    let value = value.into();
                    if value.is_empty() || value.chars().count() > 128 {
                        return Err(NorthIdentifierError);
                    }
                    Ok(Self(value))
                }
                /// Borrows the identifier text.
                pub fn as_str(&self) -> &str {
                    &self.0
                }
                /// Generates a fresh local identifier.
                pub fn generate() -> Self {
                    use std::sync::atomic::{AtomicU64, Ordering};
                    static NEXT: AtomicU64 = AtomicU64::new(1);
                    let counter = NEXT.fetch_add(1, Ordering::Relaxed);
                    let nanos = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|value| value.as_nanos())
                        .unwrap_or(0);
                    Self(format!("{}-{nanos}-{counter}", std::process::id()))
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

north_id!(NorthAgentId, NorthMessageId);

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
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(tag = "kind", content = "resource", rename_all = "snake_case")]
pub enum NorthResource {
    /// A North agent.
    Agent(NorthAgentId),
    /// A visible North message.
    Message(NorthMessageId),
    /// An open extension-defined resource.
    Extension(ExtensionResourceRef),
}

/// Applicability class of a `NorthDomain` resource.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NorthResourceKind {
    /// Agent class.
    Agent,
    /// Message class.
    Message,
    /// Open extension-defined class.
    Extension(ExtensionName),
}

/// Target of a new RAEP session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum NorthSessionTarget {
    /// An agent-backed session.
    Agent(NorthAgentId),
    /// A service/administrative session without an agent or inference.
    Service,
    /// An extension-resource session.
    Extension(ExtensionResourceRef),
}
