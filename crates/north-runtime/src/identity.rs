//! Nominal host identities, independent of inference content.

use std::fmt;

/// Boundary validation failed. Error messages never include user content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InvalidInput {
    /// Identifiers must be non-empty, at most 256 bytes and free of spaces and controls.
    #[error("invalid identity")]
    Identity,
    /// The persisted revision, observation cursor and lifecycle disagree.
    #[error("incoherent execution snapshot")]
    Snapshot,
    /// The result retention lifetime and session scope disagree.
    #[error("result lifetime incompatible with session scope")]
    ResultScope,
}

pub(crate) fn identity(value: &str) -> Result<(), InvalidInput> {
    if value.is_empty()
        || value.len() > 256
        || value.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        Err(InvalidInput::Identity)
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

/// The kind of session a host created.
///
/// The kind is committed into the persisted session fingerprint so it
/// survives process restarts without changing the storage schema. A stock
/// text-inference service accepts only [`Self::Service`] sessions; agent
/// behavior is owned by the Agent Loop extension through its own operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionKind {
    /// A host service session without an agent.
    Service,
    /// A session addressing a discovered agent definition.
    Agent,
    /// A session addressing an extension-owned resource.
    Extension,
}

impl SessionKind {
    const PREFIX: &str = "north:session";

    /// Canonical persisted label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Service => "service",
            Self::Agent => "agent",
            Self::Extension => "extension",
        }
    }

    /// Binds this kind into an otherwise opaque session fingerprint.
    ///
    /// # Errors
    /// Returns [`InvalidInput`] if the combined value violates fingerprint
    /// bounds.
    pub fn bind(self, fingerprint: &Fingerprint) -> Result<Fingerprint, InvalidInput> {
        Fingerprint::new(format!(
            "{}:{}:{}",
            Self::PREFIX,
            self.as_str(),
            fingerprint.as_str()
        ))
    }

    /// Binds an agent session to a concrete agent identity.
    ///
    /// The agent id is length-prefixed so the original fingerprint remains
    /// recoverable and the format is unambiguous.
    ///
    /// # Errors
    /// Returns [`InvalidInput`] if the combined value violates fingerprint
    /// bounds.
    pub fn bind_agent(
        agent_id: &str,
        fingerprint: &Fingerprint,
    ) -> Result<Fingerprint, InvalidInput> {
        let id_len = agent_id.len();
        Fingerprint::new(format!(
            "{}:agent:{}:{}{}",
            Self::PREFIX,
            id_len,
            agent_id,
            fingerprint.as_str()
        ))
    }

    /// Reads a kind bound by [`Self::bind`] or [`Self::bind_agent`].
    #[must_use]
    pub fn from_bound(fingerprint: &Fingerprint) -> Option<Self> {
        let rest = fingerprint
            .as_str()
            .strip_prefix(Self::PREFIX)?
            .strip_prefix(':')?;
        let (kind, payload) = rest.split_once(':')?;
        if payload.is_empty() {
            return None;
        }
        match kind {
            "service" => Some(Self::Service),
            "agent" => {
                // Accept both legacy `agent:<digest>` and current
                // `agent:<len>:<id><digest>` forms.
                let _ = Self::agent_from_bound_payload(payload);
                Some(Self::Agent)
            }
            "extension" => Some(Self::Extension),
            _ => None,
        }
    }

    /// Extracts the concrete agent id from an agent-bound fingerprint.
    #[must_use]
    pub fn agent_from_bound(fingerprint: &Fingerprint) -> Option<&str> {
        let rest = fingerprint
            .as_str()
            .strip_prefix(Self::PREFIX)?
            .strip_prefix(':')?;
        let (kind, payload) = rest.split_once(':')?;
        if kind != "agent" {
            return None;
        }
        Self::agent_from_bound_payload(payload)
    }

    fn agent_from_bound_payload(payload: &str) -> Option<&str> {
        let (len_text, rest) = payload.split_once(':')?;
        let len: usize = len_text.parse().ok()?;
        if len == 0 || rest.len() <= len || !rest.is_char_boundary(len) {
            return None;
        }
        let (agent_id, digest) = rest.split_at(len);
        if digest.is_empty() {
            return None;
        }
        Some(agent_id)
    }
}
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
