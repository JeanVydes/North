//! Pure-domain session kind and persisted agent-selection policy.

use crate::identity::{Fingerprint, InvalidInput, identity};
use std::collections::BTreeSet;

/// The kind of session a host created.
///
/// The kind is committed into the persisted session fingerprint so it survives
/// process restarts. A stock text-inference service accepts only
/// [`Self::Service`] sessions; agent behavior is owned by the Agent Loop
/// extension through its own operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionKind {
    /// A host service session without an agent.
    Service,
    /// A session fixed to a single discovered agent definition.
    Agent,
    /// An interactive workspace session selecting among authorized agents.
    AgentWorkspace,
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
            Self::AgentWorkspace => "agent_workspace",
            Self::Extension => "extension",
        }
    }

    /// Binds this kind into an otherwise opaque session fingerprint.
    ///
    /// # Errors
    /// Returns [`InvalidInput`] if the combined value violates fingerprint bounds.
    pub fn bind(self, fingerprint: &Fingerprint) -> Result<Fingerprint, InvalidInput> {
        Fingerprint::new(format!(
            "{}:{}:{}",
            Self::PREFIX,
            self.as_str(),
            fingerprint.as_str()
        ))
    }

    /// Reads a kind bound by [`Self::bind`].
    #[must_use]
    pub fn from_bound(fingerprint: &Fingerprint) -> Option<Self> {
        let rest = fingerprint
            .as_str()
            .strip_prefix(Self::PREFIX)?
            .strip_prefix(':')?;
        let (kind, digest) = rest.split_once(':')?;
        if digest.is_empty() {
            return None;
        }
        match kind {
            "service" => Some(Self::Service),
            "agent" => Some(Self::Agent),
            "agent_workspace" => Some(Self::AgentWorkspace),
            "extension" => Some(Self::Extension),
            _ => None,
        }
    }
}

/// Pure-domain persisted agent-selection policy for an owned session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionAgentBinding {
    /// Fixed to a single concrete agent identity.
    Fixed(String),
    /// Workspace restricted to an explicit non-empty allow-list.
    WorkspaceAllowList(BTreeSet<String>),
    /// Workspace permitted to select any principal-authorized agent.
    WorkspaceAllAuthorized,
}

impl SessionAgentBinding {
    const FIXED_PREFIX: &str = "fixed:";
    const ALLOW_PREFIX: &str = "allow:";
    const ALL_LABEL: &str = "all_authorized";
    /// Maximum encoded policy size in bytes for bounded storage columns.
    pub const MAX_ENCODED_BYTES: usize = 8192;

    /// Returns the fixed agent identity when this is a fixed binding.
    #[must_use]
    pub fn fixed_agent(&self) -> Option<&str> {
        match self {
            Self::Fixed(agent) => Some(agent.as_str()),
            Self::WorkspaceAllowList(_) | Self::WorkspaceAllAuthorized => None,
        }
    }

    /// Encodes the policy canonically for opaque blob/column storage.
    #[must_use]
    pub fn encode(&self) -> String {
        match self {
            Self::Fixed(agent) => format!("{}{agent}", Self::FIXED_PREFIX),
            Self::WorkspaceAllowList(agents) => {
                let joined = agents
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(",");
                format!("{}{joined}", Self::ALLOW_PREFIX)
            }
            Self::WorkspaceAllAuthorized => Self::ALL_LABEL.to_owned(),
        }
    }

    /// Decodes a canonical policy representation produced by [`Self::encode`].
    ///
    /// # Errors
    /// Returns [`InvalidInput::Identity`] on malformed, empty, or oversized text.
    pub fn decode(raw: &str) -> Result<Self, InvalidInput> {
        if raw.len() > Self::MAX_ENCODED_BYTES {
            return Err(InvalidInput::Identity);
        }
        if raw == Self::ALL_LABEL {
            return Ok(Self::WorkspaceAllAuthorized);
        }
        if let Some(agent) = raw.strip_prefix(Self::FIXED_PREFIX) {
            identity(agent)?;
            return Ok(Self::Fixed(agent.to_owned()));
        }
        if let Some(list) = raw.strip_prefix(Self::ALLOW_PREFIX) {
            let mut set = BTreeSet::new();
            for item in list.split(',') {
                identity(item)?;
                set.insert(item.to_owned());
            }
            if set.is_empty() {
                return Err(InvalidInput::Identity);
            }
            return Ok(Self::WorkspaceAllowList(set));
        }
        Err(InvalidInput::Identity)
    }

    /// Validates that this policy contains only valid non-empty identities
    /// and fits within [`Self::MAX_ENCODED_BYTES`].
    ///
    /// # Errors
    /// Returns [`InvalidInput::Identity`] for empty allow-lists, invalid ids,
    /// or oversized encodings.
    pub fn validate(&self) -> Result<(), InvalidInput> {
        match self {
            Self::Fixed(agent) => identity(agent)?,
            Self::WorkspaceAllowList(agents) => {
                if agents.is_empty() {
                    return Err(InvalidInput::Identity);
                }
                for agent in agents {
                    identity(agent)?;
                }
            }
            Self::WorkspaceAllAuthorized => {}
        }
        if self.encode().len() > Self::MAX_ENCODED_BYTES {
            return Err(InvalidInput::Identity);
        }
        Ok(())
    }
}
