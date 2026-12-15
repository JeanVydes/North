//! Bounded application results committed with execution settlement.
use crate::{ExecutionId, InvalidInput, Owner, ResultContract, SessionId, Stored};
use std::{fmt, future::Future, num::NonZeroU64};

/// Upper bound on one encoded result, excluding record metadata.
pub const MAX_RESULT_BYTES: usize = 16 * 1024;

/// Immutable bytes encoded by a consumer's versioned result contract.
/// Admission binds the contract and retention policy in its fingerprint.
#[derive(Clone, PartialEq, Eq)]
pub struct EncodedResult {
    contract: ResultContract,
    bytes: Box<[u8]>,
    expires_at: NonZeroU64,
}

impl EncodedResult {
    /// Validate the payload ceiling. Expiration is an absolute Unix millisecond.
    ///
    /// # Errors
    /// Reports payloads larger than the result byte ceiling.
    pub fn new(
        contract: ResultContract,
        bytes: Box<[u8]>,
        expires_at: NonZeroU64,
    ) -> Result<Self, InvalidInput> {
        if bytes.len() > MAX_RESULT_BYTES {
            return Err(InvalidInput::ResultSize);
        }
        Ok(Self {
            contract,
            bytes,
            expires_at,
        })
    }
    /// Exact result encoding and version chosen by the host.
    #[must_use]
    pub const fn contract(&self) -> &ResultContract {
        &self.contract
    }

    /// Encoded application data. Do not disclose without a current grant.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Absolute time at and after which the payload is not readable.
    #[must_use]
    pub const fn expires_at_unix_millis(&self) -> NonZeroU64 {
        self.expires_at
    }
}

impl fmt::Debug for EncodedResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncodedResult")
            .field("bytes_len", &self.bytes.len())
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// Retention status, independent of permission or a receipt to execute work.
#[derive(Debug, PartialEq, Eq)]
pub enum RetainedStatus {
    /// Known execution is not terminal yet.
    Pending,
    /// Terminal execution did not retain a result.
    Absent,
    /// A committed result is no longer readable.
    Expired,
    /// Value committed together with successful terminal settlement.
    Ready(EncodedResult),
}

/// Optional read-only store capability. It grants neither admission nor cancel.
pub trait RetainedResultStore {
    /// Typed backend error.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Read one coherent status in the exact open session (or absence of a
    /// session) and owner. The trusted host supplies current time and checks
    /// current disclosure authority before returning the value.
    ///
    /// # Errors
    /// Unknown executions, closed sessions and wrong scopes are all missing.
    fn read_retained(
        &self,
        owner: &Owner,
        session: Option<&SessionId>,
        id: &ExecutionId,
        as_of_unix_millis: u64,
    ) -> impl Future<Output = Stored<RetainedStatus, Self::Error>> + Send;
}
