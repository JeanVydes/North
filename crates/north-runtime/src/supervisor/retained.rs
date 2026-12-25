//! Explicit production and read authority for retained embedded behavior output.
use crate::{InvalidInput, RetentionPolicy, Submission};

type Encoder<R> = Box<dyn FnOnce(R, &mut [u8]) -> Option<usize> + Send>;

/// Admission choice for one behavior, independent of its implementation. An ordinary
/// submission uses only transient delivery. Retained mode consumes the typed result
/// and does not duplicate its ownership into a completion channel.
pub struct BehaviorRequest<R> {
    pub(super) submission: Submission,
    pub(super) encode: Option<Encoder<R>>,
}

impl<R> From<Submission> for BehaviorRequest<R> {
    fn from(submission: Submission) -> Self {
        Self {
            submission,
            encode: None,
        }
    }
}

impl Submission {
    /// Select retained-only settlement. The trusted host binds the versioned codec;
    /// the supplied slice has the full pre-reserved byte budget. Return the number of
    /// initialized output bytes. The codec must be bounded and must perform no effects.
    /// On codec failure the effect is not reattempted and no body is disclosed.
    ///
    /// # Errors
    /// Rejects a lifetime inconsistent with the submission's session scope.
    pub fn retaining<R, E>(
        self,
        policy: RetentionPolicy,
        encode: impl FnOnce(R, &mut [u8]) -> Result<usize, E> + Send + 'static,
    ) -> Result<BehaviorRequest<R>, InvalidInput> {
        Ok(BehaviorRequest {
            submission: self.with_retention(policy)?,
            encode: Some(Box::new(move |value, output| encode(value, output).ok())),
        })
    }
}

/// One local read grant, fixed to the issuing supervisor's store instance.
/// It cannot submit, cancel, rebind or mint another reader.
pub struct RetainedReader<S: crate::Store> {
    shared: std::sync::Arc<super::Shared<S>>,
    scope: crate::ResultReadScope,
}

impl<S: crate::Store + Send + Sync + 'static> super::Supervisor<S> {
    /// Issue only after the trusted host authorizes disclosure of this exact scope.
    /// Neither a receipt nor an observation reader can mint a retained read grant.
    ///
    /// # Errors
    /// Rejects a foreign owner, revoked grant or an unsupported store profile.
    pub fn retained_result_reader(
        &self,
        owner: &crate::Owner,
        session: Option<crate::SessionId>,
        execution: crate::ExecutionId,
        contract: crate::ResultContract,
        revoked: tokio_util::sync::CancellationToken,
    ) -> super::Supervised<RetainedReader<S>, S::Error> {
        self.shared.authorize(owner)?;
        if revoked.is_cancelled() {
            return Err(super::SupervisionError::Missing);
        }
        self.shared
            .store
            .check_result_support()
            .map_err(super::store_error)?;
        Ok(RetainedReader {
            shared: std::sync::Arc::clone(&self.shared),
            scope: crate::ResultReadScope {
                owner: owner.clone(),
                session,
                execution,
                contract,
                revoked,
                submission: None,
            },
        })
    }

    /// Issue a reader bound to the exact admitted request and retention policy.
    ///
    /// # Errors
    /// Rejects unsupported retention, invalid grants or a transient submission.
    pub fn retained_submission_reader(
        &self,
        owner: &crate::Owner,
        submission: &Submission,
        revoked: tokio_util::sync::CancellationToken,
    ) -> super::Supervised<RetainedReader<S>, S::Error> {
        let policy = submission
            .retention()
            .ok_or(super::SupervisionError::Missing)?;
        let mut reader = self.retained_result_reader(
            owner,
            submission.session().cloned(),
            submission.execution().clone(),
            policy.contract().clone(),
            revoked,
        )?;
        reader.scope.submission = Some(submission.clone());
        Ok(reader)
    }
}

impl<S: crate::Store + Send + Sync + 'static> RetainedReader<S> {
    /// Copy at most the authorized result length. Revocation never cancels the behavior.
    ///
    /// # Errors
    /// Missing for foreign, closed, revoked, non-retained or wrong-codec scope.
    pub async fn read(&self) -> super::Supervised<crate::RetainedStatus, S::Error> {
        if self.scope.revoked() {
            return Err(super::SupervisionError::Missing);
        }
        let result = self.shared.store.read_retained(&self.scope).await;
        // A backend can suspend after checking the grant. Never hand its
        // response to the caller after the grant has been revoked.
        if self.scope.revoked() {
            return Err(super::SupervisionError::Missing);
        }
        result.map_err(super::store_error)
    }
}
