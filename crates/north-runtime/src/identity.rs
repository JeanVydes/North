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
    /// Encoded result exceeds the retention ceiling.
    #[error("encoded result exceeds retention limit")]
    ResultSize,
    /// Retention duration must be whole milliseconds within the permitted range.
    #[error("invalid result retention duration")]
    ResultTtl,
    /// A UTC timestamp is unavailable or arithmetic exceeded its representation.
    #[error("result time unavailable")]
    ResultTime,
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
/// An encoding name and an explicit nonzero version, independent of RAEP.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ResultContract {
    canonical: String,
    version: std::num::NonZeroU32,
}

impl ResultContract {
    /// Validate an encoding name and version. A colon separates them on disk.
    ///
    /// # Errors
    /// Rejects an invalid name or a canonical identity over the byte ceiling.
    pub fn new(
        name: impl Into<String>,
        version: std::num::NonZeroU32,
    ) -> Result<Self, InvalidInput> {
        let name = name.into();
        identity(&name)?;
        if name.contains(':') {
            return Err(InvalidInput::Identity);
        }
        let canonical = format!("{name}:{version}");
        identity(&canonical)?;
        Ok(Self { canonical, version })
    }

    /// Decode the exact canonical identity without accepting aliases.
    ///
    /// # Errors
    /// Rejects an invalid identity, missing or zero version, or a noncanonical
    /// version representation.
    pub fn parse(value: impl Into<String>) -> Result<Self, InvalidInput> {
        let value = value.into();
        identity(&value)?;
        let (name, version) = value.rsplit_once(':').ok_or(InvalidInput::Identity)?;
        let version = version.parse().map_err(|_| InvalidInput::Identity)?;
        let result = Self::new(name, version)?;
        if result.canonical != value {
            return Err(InvalidInput::Identity);
        }
        Ok(result)
    }

    /// Exact name and version used for receipts and persistence.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.canonical
    }

    /// Explicit application encoding version.
    #[must_use]
    pub const fn version(&self) -> std::num::NonZeroU32 {
        self.version
    }
}

impl fmt::Debug for ResultContract {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ResultContract([redacted])")
    }
}

#[test]
fn canonical_encoding_contract_requires_a_nonzero_version() -> Result<(), InvalidInput> {
    let version = std::num::NonZeroU32::MIN;
    let contract = ResultContract::new("example.encoding", version)?;
    assert_eq!(contract.as_str(), "example.encoding:1");
    assert_eq!(contract.version(), version);
    assert_eq!(ResultContract::parse(contract.as_str())?, contract);
    for invalid in [
        "example.encoding",
        "name:0",
        "name:01",
        "name:+1",
        "name:extra:1",
        ":1",
    ] {
        assert!(ResultContract::parse(invalid).is_err());
    }
    Ok(())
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
