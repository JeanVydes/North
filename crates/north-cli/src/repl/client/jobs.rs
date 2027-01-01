//! Typed REPL bridge over the platform-agnostic `NorthClient` Jobs contract.

use super::connection::{ReplClient, ReplClientError};
use north_domain::jobs::{
    JobCancelOutcome, JobDetachOutcome, JobId, JobOutputChunk, JobSummary, OutputStream,
};

impl ReplClient {
    /// Lists authorized jobs in the attached session newest-first.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on failure or denial.
    pub async fn list_jobs(
        &mut self,
        limit: Option<usize>,
        active_only: bool,
    ) -> Result<Vec<JobSummary>, ReplClientError> {
        self.inner
            .list_jobs(limit, active_only)
            .await
            .map_err(Into::into)
    }

    /// Inspects one authorized job in the attached session.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on unknown/foreign job or failure.
    pub async fn inspect_job(&mut self, job_id: JobId) -> Result<JobSummary, ReplClientError> {
        self.inner.inspect_job(job_id).await.map_err(Into::into)
    }

    /// Reads bounded incremental output starting at `cursor`.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on unknown/foreign job or failure.
    pub async fn read_job_output(
        &mut self,
        job_id: JobId,
        stream: Option<OutputStream>,
        cursor: u64,
        max_bytes: Option<usize>,
    ) -> Result<JobOutputChunk, ReplClientError> {
        self.inner
            .read_job_output(job_id, stream, cursor, max_bytes)
            .await
            .map_err(Into::into)
    }

    /// Waits up to `timeout_ms` for a job to settle without cancelling or detaching it.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on unknown/foreign job or failure.
    pub async fn wait_job(
        &mut self,
        job_id: JobId,
        timeout_ms: Option<u64>,
    ) -> Result<(JobSummary, bool), ReplClientError> {
        self.inner
            .wait_job(job_id, timeout_ms)
            .await
            .map_err(Into::into)
    }

    /// Requests idempotent cancellation of a job in the attached session.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on unknown/foreign job or failure.
    pub async fn cancel_job(&mut self, job_id: JobId) -> Result<JobCancelOutcome, ReplClientError> {
        self.inner.cancel_job(job_id).await.map_err(Into::into)
    }

    /// Detaches an active foreground job in the attached session.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on unknown/foreign job or failure.
    pub async fn detach_job(&mut self, job_id: JobId) -> Result<JobDetachOutcome, ReplClientError> {
        self.inner.detach_job(job_id).await.map_err(Into::into)
    }
}
