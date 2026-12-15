//! Scoped staging and disclosure of a behavior result.

/// A one-use port for the current behavior to stage the host's encoded result.
/// It carries no read, cancellation or admission authority.
pub struct ResultSender {
    pub(super) sender: tokio::sync::oneshot::Sender<crate::EncodedResult>,
    pub(super) contract: crate::ResultContract,
    pub(super) max_encoded_bytes: std::num::NonZeroUsize,
}

/// Failure to stage a result in the parent's bounded completion slot.
#[derive(Debug, thiserror::Error)]
pub enum StageError {
    /// Bytes exceed the bounded result envelope.
    #[error(transparent)]
    Invalid(#[from] crate::InvalidInput),
    /// The parent no longer accepts a staged result.
    #[error("result staging closed")]
    Closed,
}

impl ResultSender {
    /// Budget to enforce while encoding, before materializing encoded bytes.
    #[must_use]
    pub const fn max_encoded_bytes(&self) -> std::num::NonZeroUsize {
        self.max_encoded_bytes
    }

    /// Stage bytes encoded by the versioned contract selected by the host.
    /// They remain private until successful terminal commit.
    ///
    /// # Errors
    /// Rejects oversized data or a closed result channel.
    pub fn stage(self, bytes: Box<[u8]>) -> Result<(), StageError> {
        let result = crate::EncodedResult::new(self.contract, self.max_encoded_bytes, bytes)?;
        self.sender.send(result).map_err(|_| StageError::Closed)
    }
}

/// Read one execution's retained value without admission, cancellation or SDK
/// observation authority. The host grants this scope and controls revocation.
pub struct RetainedReader<S: crate::Store> {
    shared: std::sync::Arc<super::Shared<S>>,
    owner: crate::Owner,
    session: Option<crate::SessionId>,
    id: crate::ExecutionId,
    revoked: tokio_util::sync::CancellationToken,
}

impl<S: crate::Store + crate::RetainedResultStore + Send + Sync + 'static> super::Supervisor<S> {
    /// Bind one exact result read after the host checks current disclosure authority.
    /// The host must revoke the grant when that authority changes.
    ///
    /// # Errors
    /// Rejects a foreign owner or revoked grant. Scope is verified by the store on read.
    pub fn retained_result_reader(
        &self,
        owner: &crate::Owner,
        session: Option<crate::SessionId>,
        id: crate::ExecutionId,
        revoked: tokio_util::sync::CancellationToken,
    ) -> super::Supervised<RetainedReader<S>, <S as crate::Store>::Error> {
        self.shared.authorize(owner)?;
        if revoked.is_cancelled() {
            return Err(super::SupervisionError::Missing);
        }
        Ok(RetainedReader {
            shared: std::sync::Arc::clone(&self.shared),
            owner: owner.clone(),
            session,
            id,
            revoked,
        })
    }
}

impl<S> RetainedReader<S>
where
    S: crate::Store
        + crate::RetainedResultStore<Error = <S as crate::Store>::Error>
        + Send
        + Sync
        + 'static,
{
    /// Read under the fixed grant and enforce expiry at disclosure.
    ///
    /// # Errors
    /// Reports revoked or missing scopes and uncertain backend or clock reads.
    pub async fn read(
        &self,
    ) -> super::Supervised<crate::RetainedStatus, <S as crate::Store>::Error> {
        let result = self.lookup().await?;
        let crate::RetainedStatus::Ready(value) = &result else {
            return Ok(result);
        };
        let now = crate::UtcMillis::try_from(std::time::SystemTime::now())
            .map_err(|_| super::SupervisionError::Unknown)?;
        if now < value.expires_at() {
            return Ok(result);
        }
        // The deadline passed after the store snapshot. Obtain an authoritative
        // expiry proof rather than mint one here without recording the clock floor.
        let fresh = self.lookup().await?;
        if matches!(fresh, crate::RetainedStatus::Ready(_)) {
            return Err(super::SupervisionError::Unknown);
        }
        Ok(fresh)
    }

    async fn lookup(&self) -> super::Supervised<crate::RetainedStatus, <S as crate::Store>::Error> {
        if self.revoked.is_cancelled() {
            return Err(super::SupervisionError::Missing);
        }
        let result = self
            .shared
            .store
            .read_retained(&self.owner, self.session.as_ref(), &self.id)
            .await;
        if self.revoked.is_cancelled() {
            return Err(super::SupervisionError::Missing);
        }
        result.map_err(super::store_error)
    }
}
