//! Typed application result policy and the retained read contract.
use crate::{ExecutionId, InvalidInput, Owner, ResultContract, SessionId, Stored};
use std::{
    fmt,
    future::Future,
    num::NonZeroUsize,
    time::{SystemTime, UNIX_EPOCH},
};

/// An absolute UTC timestamp measured in whole Unix milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct UtcMillis(u64);

impl UtcMillis {
    /// Reconstruct persisted time. This does not establish a clock observation.
    #[must_use]
    pub const fn from_unix_millis(value: u64) -> Self {
        Self(value)
    }

    /// Exact timestamp for persistence.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl TryFrom<SystemTime> for UtcMillis {
    type Error = InvalidInput;

    fn try_from(observed: SystemTime) -> Result<Self, Self::Error> {
        let duration = observed
            .duration_since(UNIX_EPOCH)
            .map_err(|_| InvalidInput::ResultTime)?;
        u64::try_from(duration.as_millis())
            .map(Self)
            .map_err(|_| InvalidInput::ResultTime)
    }
}

/// Nonzero whole-millisecond retention duration. Adapters define supported limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResultTtl(u64);

impl ResultTtl {
    /// Validate the duration before admission.
    ///
    /// # Errors
    /// Rejects zero. An adapter may reject durations it cannot support.
    pub fn new(milliseconds: u64) -> Result<Self, InvalidInput> {
        if milliseconds != 0 {
            Ok(Self(milliseconds))
        } else {
            Err(InvalidInput::ResultTtl)
        }
    }

    /// Duration for persistence, in whole milliseconds.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Derive a deadline from the trusted sample used to commit settlement.
    ///
    /// # Errors
    /// Rejects timestamp overflow.
    pub fn expires_at(self, settled_at: UtcMillis) -> Result<UtcMillis, InvalidInput> {
        settled_at
            .0
            .checked_add(self.0)
            .map(UtcMillis)
            .ok_or(InvalidInput::ResultTime)
    }
}

/// Exact versioned encoding, duration, and encoded byte budget admitted with a behavior.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetentionPolicy {
    contract: ResultContract,
    ttl: ResultTtl,
    max_encoded_bytes: NonZeroUsize,
}

impl RetentionPolicy {
    /// Configure retention explicitly before admission.
    #[must_use]
    pub const fn new(
        contract: ResultContract,
        ttl: ResultTtl,
        max_encoded_bytes: NonZeroUsize,
    ) -> Self {
        Self {
            contract,
            ttl,
            max_encoded_bytes,
        }
    }

    /// Maximum bytes in one encoded result, excluding all other allocations.
    #[must_use]
    pub const fn max_encoded_bytes(&self) -> NonZeroUsize {
        self.max_encoded_bytes
    }

    /// Check encoding identity and length independently of how bytes were created.
    #[must_use]
    pub fn accepts(&self, result: &EncodedResult) -> bool {
        result.contract() == self.contract() && result.bytes().len() <= self.max_encoded_bytes.get()
    }

    /// Exact application encoding name and version.
    #[must_use]
    pub const fn contract(&self) -> &ResultContract {
        &self.contract
    }

    /// Duration measured from retained settlement, not from admission.
    #[must_use]
    pub const fn ttl(&self) -> ResultTtl {
        self.ttl
    }
}

/// Immutable bounded application bytes. These alone are not a retained result.
#[derive(Clone, PartialEq, Eq)]
pub struct EncodedResult {
    contract: ResultContract,
    bytes: Box<[u8]>,
}

impl EncodedResult {
    /// Validate the encoded payload size.
    ///
    /// # Errors
    /// Rejects payloads exceeding the supplied application budget. This does not bound
    /// the allocation already made by the trusted caller; encode with a bound first.
    pub fn new(
        contract: ResultContract,
        max_encoded_bytes: NonZeroUsize,
        bytes: Box<[u8]>,
    ) -> Result<Self, InvalidInput> {
        if bytes.len() > max_encoded_bytes.get() {
            return Err(InvalidInput::ResultSize);
        }
        Ok(Self { contract, bytes })
    }

    /// Exact versioned result encoding.
    #[must_use]
    pub const fn contract(&self) -> &ResultContract {
        &self.contract
    }

    /// Encoded application data. Disclosure requires a current read grant.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl fmt::Debug for EncodedResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncodedResult")
            .field("bytes_len", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

/// Result returned only after an authoritative commit under a retained policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetainedValue {
    value: EncodedResult,
    expires_at: UtcMillis,
}

impl RetainedValue {
    /// Construct from a committed adapter record; this cannot commit a result.
    #[must_use]
    pub const fn new(value: EncodedResult, expires_at: UtcMillis) -> Self {
        Self { value, expires_at }
    }

    /// Original encoding name and version.
    #[must_use]
    pub const fn contract(&self) -> &ResultContract {
        self.value.contract()
    }

    /// Encoded application data.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        self.value.bytes()
    }

    /// At and after this instant the value cannot be disclosed.
    #[must_use]
    pub const fn expires_at(&self) -> UtcMillis {
        self.expires_at
    }
}

/// Retention status independent of permission or a receipt to execute work.
#[derive(Debug, PartialEq, Eq)]
pub enum RetainedStatus {
    /// Known execution is not terminal yet.
    Pending,
    /// Terminal execution did not retain a result.
    Absent,
    /// A committed result is no longer readable.
    Expired,
    /// Value committed together with successful terminal settlement.
    Ready(RetainedValue),
}

/// Optional scoped read capability. It grants neither admission nor cancel.
pub trait RetainedResultStore {
    /// Typed backend error.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Read within the exact open session (or absence of a session) and owner.
    /// Sample trusted time under storage authority; never accept caller time.
    ///
    /// # Errors
    /// Rejects unknown or foreign scope, unprovable time, and backend failures.
    fn read_retained(
        &self,
        owner: &Owner,
        session: Option<&SessionId>,
        id: &ExecutionId,
    ) -> impl Future<Output = Stored<RetainedStatus, Self::Error>> + Send;
}
