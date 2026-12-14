//! Nominal host identities and bounded text at the inference boundary.

use std::fmt;

/// Boundary validation failed. Error messages never include user content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InvalidInput {
    /// Identifiers must be non-empty, at most 256 bytes and free of spaces and controls.
    #[error("invalid identity")]
    Identity,
    /// A text fragment must fit its byte envelope and be non-empty.
    #[error("invalid text size")]
    Text,
    /// The persisted revision, observation cursor and lifecycle disagree.
    #[error("incoherent execution snapshot")]
    Snapshot,
}

fn identity(value: &str) -> Result<(), InvalidInput> {
    if value.is_empty()
        || value.len() > 256
        || value.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        Err(InvalidInput::Identity)
    } else {
        Ok(())
    }
}

fn text(value: &str) -> Result<(), InvalidInput> {
    if value.is_empty() || value.len() > 65_536 {
        Err(InvalidInput::Text)
    } else {
        Ok(())
    }
}

macro_rules! bounded {
    ($name:ident, $doc:literal, $validate:ident) => {
        #[doc = $doc]
        #[derive(Clone, PartialEq, Eq, Hash)]
        pub struct $name(String);

        impl $name {
            /// Parses the exact value without normalizing it.
            ///
            /// # Errors
            /// Returns [`InvalidInput`] for an invalid representation.
            pub fn new(value: impl Into<String>) -> Result<Self, InvalidInput> {
                let value = value.into();
                $validate(&value)?;
                Ok(Self(value))
            }

            /// Borrows the validated representation for an authorized consumer.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }

            /// Transfers the validated representation into a boundary adapter.
            #[must_use]
            pub fn into_string(self) -> String {
                self.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($name), "([redacted])"))
            }
        }
    };
}

bounded!(
    PrincipalId,
    "Host identity of an authenticated actor.",
    identity
);
bounded!(ScopeId, "Independent ownership namespace.", identity);
bounded!(
    SessionId,
    "Optional grouping within an owner, not a conversation.",
    identity
);
bounded!(
    RequestKey,
    "Stable request identity within an owner and operation.",
    identity
);
bounded!(
    ExecutionId,
    "Stable identity of one admitted execution.",
    identity
);
bounded!(
    Fingerprint,
    "Host-computed commitment to the exact request semantics.",
    identity
);
bounded!(Prompt, "Non-empty inference text of at most 64 KiB.", text);
bounded!(
    Delta,
    "Non-empty UTF-8 output fragment of at most 64 KiB.",
    text
);

/// Identity of a storage partition, not a grant or a bearer credential.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Owner {
    principal: PrincipalId,
    scope: ScopeId,
}

impl Owner {
    /// Selects the intersection of a principal and an authorized namespace.
    #[must_use]
    pub const fn new(principal: PrincipalId, scope: ScopeId) -> Self {
        Self { principal, scope }
    }

    /// Authenticated actor.
    #[must_use]
    pub const fn principal(&self) -> &PrincipalId {
        &self.principal
    }

    /// Namespace belonging to the actor.
    #[must_use]
    pub const fn scope(&self) -> &ScopeId {
        &self.scope
    }
}
