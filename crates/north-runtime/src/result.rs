//! Admission policy for an embedded behavior’s optional, host-authorized result.
use crate::{InvalidInput, identity};
use std::{
    fmt,
    num::{NonZeroU32, NonZeroU64, NonZeroUsize},
    time::Duration,
};

/// Exact host-defined result encoding. It is not a RAEP operation.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ResultContract {
    name: String,
    version: NonZeroU32,
}

impl ResultContract {
    /// Parse a bounded encoding name without normalizing it.
    ///
    /// # Errors
    /// Rejects an empty name, whitespace, controls or a name over the ID ceiling.
    pub fn new(name: impl Into<String>, version: NonZeroU32) -> Result<Self, InvalidInput> {
        let name = name.into();
        identity::identity(&name)?;
        Ok(Self { name, version })
    }

    /// Returns the bounded encoding name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the version of this encoding contract.
    #[must_use]
    pub const fn version(&self) -> NonZeroU32 {
        self.version
    }
}

impl fmt::Debug for ResultContract {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResultContract")
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

/// A finite window measured in milliseconds from successful settlement.
/// Session-scoped retention explicitly consents to earlier removal on Close.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultLifetime {
    /// For a behavior admitted without a session.
    Elapsed(NonZeroU64),
    /// For a sessioned behavior; only its result body can be retired on Close.
    ElapsedOrSessionClose(NonZeroU64),
}

impl ResultLifetime {
    pub(crate) const fn is_sessioned(self) -> bool {
        matches!(self, Self::ElapsedOrSessionClose(_))
    }

    /// Exact duration; no absolute timestamp or unchecked deadline addition.
    #[must_use]
    pub const fn duration(self) -> Duration {
        let (Self::Elapsed(ms) | Self::ElapsedOrSessionClose(ms)) = self;
        Duration::from_millis(ms.get())
    }
}

/// Exact commitment compared together with owner, scope, key and host fingerprint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetentionPolicy {
    contract: ResultContract,
    lifetime: ResultLifetime,
    max_bytes: NonZeroUsize,
}

impl RetentionPolicy {
    /// Select the encoding, lifetime and maximum bytes before any effect.
    #[must_use]
    pub const fn new(
        contract: ResultContract,
        lifetime: ResultLifetime,
        max_bytes: NonZeroUsize,
    ) -> Self {
        Self {
            contract,
            lifetime,
            max_bytes,
        }
    }

    /// The exact versioned codec under which disclosure is authorized.
    #[must_use]
    pub const fn contract(&self) -> &ResultContract {
        &self.contract
    }

    /// The retention condition accepted before admission.
    #[must_use]
    pub const fn lifetime(&self) -> ResultLifetime {
        self.lifetime
    }

    /// Maximum application allocation reserved at admission, in bytes.
    #[must_use]
    pub const fn max_bytes(&self) -> NonZeroUsize {
        self.max_bytes
    }
}

/// One owned encoding buffer. Its complete backing remains charged until discarded.
#[derive(PartialEq, Eq)]
pub struct EncodedResult {
    contract: ResultContract,
    storage: Box<[u8]>,
    used: usize,
}

impl EncodedResult {
    pub(crate) fn finish(policy: RetentionPolicy, storage: Box<[u8]>, used: usize) -> Option<Self> {
        (used <= storage.len()).then_some(Self {
            contract: policy.contract,
            storage,
            used,
        })
    }

    /// Rehydrates an owned encoded result keeping its original reserved backing size.
    #[must_use]
    pub fn from_persisted(
        contract: ResultContract,
        bytes: &[u8],
        reservation: usize,
    ) -> Option<Self> {
        if bytes.len() > reservation {
            return None;
        }
        let mut storage = Vec::new();
        storage.try_reserve_exact(reservation).ok()?;
        storage.resize(reservation, 0);
        storage.get_mut(..bytes.len())?.copy_from_slice(bytes);
        Some(Self {
            contract,
            storage: storage.into_boxed_slice(),
            used: bytes.len(),
        })
    }

    /// The codec which produced this value.
    #[must_use]
    pub const fn contract(&self) -> &ResultContract {
        &self.contract
    }

    /// Whole reserved backing, not allocator metadata or process RSS.
    #[must_use]
    pub fn reservation(&self) -> usize {
        self.storage.len()
    }

    /// Only the bytes actually produced by the codec, never unused capacity.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        self.storage.get(..self.used).unwrap_or_default()
    }
}

impl fmt::Debug for EncodedResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncodedResult")
            .field("encoded_len", &self.used)
            .finish_non_exhaustive()
    }
}

/// Authoritative outcome of a permitted local result read; not permission to run.
#[derive(PartialEq, Eq)]
pub enum RetainedStatus {
    /// The body has not reached authoritative settlement.
    Pending,
    /// Terminal outcome without a body, with its original effect uncertainty intact.
    Unavailable(crate::Outcome),
    /// The original body expired and cannot be regenerated or redispatched.
    Expired,
    /// An independently owned, bounded copy delivered to this local grant.
    Ready(Vec<u8>),
}

impl fmt::Debug for RetainedStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pending => f.write_str("Pending"),
            Self::Unavailable(outcome) => f.debug_tuple("Unavailable").field(outcome).finish(),
            Self::Expired => f.write_str("Expired"),
            Self::Ready(bytes) => f
                .debug_struct("Ready")
                .field("encoded_len", &bytes.len())
                .finish_non_exhaustive(),
        }
    }
}

/// A fixed scope created only at trusted host composition. Holding this value
/// does not grant admission, cancellation or the ability to choose other identities.
pub struct ResultReadScope {
    pub(crate) owner: crate::Owner,
    pub(crate) session: Option<crate::SessionId>,
    pub(crate) execution: crate::ExecutionId,
    pub(crate) contract: ResultContract,
    pub(crate) revoked: tokio_util::sync::CancellationToken,
    pub(crate) submission: Option<crate::Submission>,
}

impl ResultReadScope {
    /// Produces an owned copy sharing the exact live revocation token for
    /// adapters that execute storage reads on a dedicated worker thread.
    #[must_use]
    pub fn owned_copy(&self) -> Self {
        Self {
            owner: self.owner.clone(),
            session: self.session.clone(),
            execution: self.execution.clone(),
            contract: self.contract.clone(),
            revoked: self.revoked.clone(),
            submission: self.submission.clone(),
        }
    }

    /// Verify the complete admission receipt when the grant binds a submission.
    #[must_use]
    pub fn matches_receipt(
        &self,
        key: &crate::RequestKey,
        fingerprint: &crate::Fingerprint,
        policy: Option<&crate::RetentionPolicy>,
    ) -> bool {
        self.submission.as_ref().is_none_or(|submission| {
            submission.key() == key
                && submission.fingerprint() == fingerprint
                && submission.retention() == policy
        })
    }

    /// Canonical owner already authorized by the host.
    #[must_use]
    pub const fn owner(&self) -> &crate::Owner {
        &self.owner
    }

    /// Exact permitted execution, independent of receipt replay.
    #[must_use]
    pub const fn execution(&self) -> &crate::ExecutionId {
        &self.execution
    }

    /// Exact open session, or deliberately unscoped execution.
    #[must_use]
    pub fn session(&self) -> Option<&crate::SessionId> {
        self.session.as_ref()
    }

    /// The only encoding authorized for this grant.
    #[must_use]
    pub const fn contract(&self) -> &ResultContract {
        &self.contract
    }

    /// Check immediately before the authorized handoff, within the store order.
    #[must_use]
    pub fn revoked(&self) -> bool {
        self.revoked.is_cancelled()
    }
}
