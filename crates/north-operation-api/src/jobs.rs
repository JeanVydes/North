//! Public, provider-agnostic Jobs capability contract and RAEP operation adapters.
//!
//! Extensions implementing job management (e.g. Shell, build runners, indexers)
//! implement [`JobsProvider`] and register the canonical `north.jobs.query@0.1.0`
//! and `north.jobs.control@0.1.0` operations via [`contribute_jobs`].
//!
//! Authorization invariant: [`JobScope`] is constructed strictly from the
//! host-authenticated RAEP `(InvocationContext::principal(), ResourceRef::Session)`.
//! Providers must return [`JobsError::NotFound`] for both unknown and foreign
//! `JobId`s so identifier guessing never leaks existence.

mod sources;

pub use north_domain::jobs::{
    JOBS_CONTROL_CONTRACT, JOBS_CONTROL_VERSION, JOBS_QUERY_CONTRACT, JOBS_QUERY_VERSION,
    JobCancelOutcome, JobControlRequest, JobControlResponse, JobDetachOutcome, JobId, JobLifecycle,
    JobOutcome, JobOutputChunk, JobQueryRequest, JobQueryResponse, JobStatus, JobSummary,
    OutputStream,
};
pub use sources::{contribute_jobs, jobs_control_source, jobs_query_source};

use async_trait::async_trait;
use raep_types::{Principal, SessionId};
use std::time::Duration;
use thiserror::Error;
use tokio_util::sync::CancellationToken;

/// Host-authenticated ownership scope for all [`JobsProvider`] calls.
///
/// Never accepted from client request payloads.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JobScope {
    /// Authenticated caller principal.
    pub principal: Principal,
    /// Authorized RAEP session identifier.
    pub session: SessionId,
}

impl JobScope {
    /// Constructs a scope from verified host identity components.
    #[must_use]
    pub const fn new(principal: Principal, session: SessionId) -> Self {
        Self { principal, session }
    }
}

/// Typed errors returned by [`JobsProvider`].
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum JobsError {
    /// Unknown, evicted, or cross-scope job identifier (never distinguish).
    #[error("job not found")]
    NotFound,
    /// Requested action or stream is unsupported by this provider/job.
    #[error("job operation unsupported")]
    Unsupported,
    /// Bounded wait timed out while the job remained active.
    #[error("timed out waiting for job")]
    TimedOut,
    /// Caller cancelled an in-flight wait (does not cancel the observed job).
    #[error("job wait cancelled")]
    Cancelled,
    /// Host/provider is shutting down.
    #[error("jobs provider shutting down")]
    ShuttingDown,
    /// Temporary or internal provider failure.
    #[error("jobs provider unavailable")]
    Unavailable,
}

/// Agnostic provider trait for observing and controlling session-scoped jobs.
#[async_trait]
pub trait JobsProvider: Send + Sync {
    /// Lists authorized jobs in `scope` newest-first, bounded by `limit`.
    ///
    /// # Errors
    /// Returns [`JobsError`] if listing cannot be completed.
    async fn list(
        &self,
        scope: &JobScope,
        limit: Option<usize>,
        active_only: bool,
    ) -> Result<Vec<JobSummary>, JobsError>;

    /// Returns one authorized job snapshot, or [`JobsError::NotFound`].
    ///
    /// # Errors
    /// Returns [`JobsError::NotFound`] for unknown or foreign `job_id`.
    async fn inspect(&self, scope: &JobScope, job_id: JobId) -> Result<JobSummary, JobsError>;

    /// Reads bounded incremental output starting at `cursor`.
    ///
    /// # Errors
    /// Returns [`JobsError::NotFound`] for unknown or foreign `job_id`.
    async fn read_output(
        &self,
        scope: &JobScope,
        job_id: JobId,
        stream: Option<OutputStream>,
        cursor: u64,
        max_bytes: Option<usize>,
    ) -> Result<JobOutputChunk, JobsError>;

    /// Waits up to `timeout` (or `cancel`) for a job to settle without cancelling it.
    ///
    /// Implementations should return [`JobsError::TimedOut`] when the deadline expires
    /// while the job stays running; the RAEP adapter translates that to
    /// `JobControlResponse::Waited { job, timed_out: true }` when inspectable.
    ///
    /// # Errors
    /// Returns [`JobsError::NotFound`], [`JobsError::TimedOut`], or [`JobsError::Cancelled`].
    async fn wait(
        &self,
        scope: &JobScope,
        job_id: JobId,
        timeout: Option<Duration>,
        cancel: CancellationToken,
    ) -> Result<JobSummary, JobsError>;

    /// Requests idempotent cancellation of a job inside `scope`.
    ///
    /// # Errors
    /// Returns [`JobsError::NotFound`] for unknown or foreign `job_id`.
    async fn cancel(&self, scope: &JobScope, job_id: JobId) -> Result<JobCancelOutcome, JobsError>;

    /// Detaches an active foreground job inside `scope` without interrupting it.
    ///
    /// # Errors
    /// Returns [`JobsError::NotFound`] or [`JobsError::Unsupported`].
    async fn detach(&self, scope: &JobScope, job_id: JobId) -> Result<JobDetachOutcome, JobsError>;
}
