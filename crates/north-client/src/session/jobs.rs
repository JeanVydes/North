//! Platform- and representation-agnostic Jobs client methods over RAEP 3.0.

use super::NorthClient;
use crate::clock::ClientClock;
use crate::errors::ClientCoreError;
use crate::requests::TypedInvocation;
use north_domain::jobs::{
    JOBS_CONTROL_CONTRACT, JOBS_CONTROL_VERSION, JOBS_QUERY_CONTRACT, JOBS_QUERY_VERSION,
    JobCancelOutcome, JobControlRequest, JobControlResponse, JobDetachOutcome, JobId,
    JobOutputChunk, JobQueryRequest, JobQueryResponse, JobSummary, OutputStream,
};
use north_domain::{
    ContractVersion, ExtensionName, InvocationId, InvocationOutcome, NorthDomain,
    OperationContractId, ResourceRef,
};
use raep_client::Carrier;
use serde::{Serialize, de::DeserializeOwned};

fn contract_id<E: std::error::Error + 'static>(
    name: &'static str,
    version: &'static str,
) -> Result<OperationContractId, ClientCoreError<E>> {
    Ok(OperationContractId {
        name: ExtensionName::new(name)
            .map_err(|_| ClientCoreError::Protocol("invalid jobs contract name"))?,
        version: ContractVersion::new(version)
            .map_err(|_| ClientCoreError::Protocol("invalid jobs contract version"))?,
    })
}

impl<C: Carrier<NorthDomain>, K: ClientClock> NorthClient<C, K> {
    async fn invoke_jobs_op<I: Serialize, O: DeserializeOwned>(
        &mut self,
        name: &'static str,
        version: &'static str,
        input: I,
    ) -> Result<O, ClientCoreError<C::Error>> {
        let session = self.require_attachment()?.session.clone();
        let contract = contract_id(name, version)?;
        let outcome = self
            .invoke_typed::<I, O>(TypedInvocation {
                invocation: InvocationId::generate(),
                contract,
                resource: ResourceRef::Session(session),
                input,
            })
            .await?;
        match outcome {
            InvocationOutcome::Returned(value) => Ok(value),
            InvocationOutcome::Started(_) => Err(ClientCoreError::Protocol(
                "expected synchronous jobs response",
            )),
        }
    }

    /// Lists authorized jobs in the attached session newest-first.
    ///
    /// # Errors
    /// Returns [`ClientCoreError`] on attachment, transport, rejection, or protocol errors.
    pub async fn list_jobs(
        &mut self,
        limit: Option<usize>,
        active_only: bool,
    ) -> Result<Vec<JobSummary>, ClientCoreError<C::Error>> {
        match self
            .invoke_jobs_op(
                JOBS_QUERY_CONTRACT,
                JOBS_QUERY_VERSION,
                JobQueryRequest::List { limit, active_only },
            )
            .await?
        {
            JobQueryResponse::List { jobs } => Ok(jobs),
            _ => Err(ClientCoreError::Protocol("expected jobs list response")),
        }
    }

    /// Inspects one authorized job in the attached session.
    ///
    /// # Errors
    /// Returns [`ClientCoreError`] on unknown/foreign job, transport, or protocol errors.
    pub async fn inspect_job(
        &mut self,
        job_id: JobId,
    ) -> Result<JobSummary, ClientCoreError<C::Error>> {
        match self
            .invoke_jobs_op(
                JOBS_QUERY_CONTRACT,
                JOBS_QUERY_VERSION,
                JobQueryRequest::Inspect { job_id },
            )
            .await?
        {
            JobQueryResponse::Job(job) => Ok(job),
            _ => Err(ClientCoreError::Protocol("expected job inspect response")),
        }
    }

    /// Reads bounded incremental output starting at `cursor`.
    ///
    /// # Errors
    /// Returns [`ClientCoreError`] on unknown/foreign job, transport, or protocol errors.
    pub async fn read_job_output(
        &mut self,
        job_id: JobId,
        stream: Option<OutputStream>,
        cursor: u64,
        max_bytes: Option<usize>,
    ) -> Result<JobOutputChunk, ClientCoreError<C::Error>> {
        match self
            .invoke_jobs_op(
                JOBS_QUERY_CONTRACT,
                JOBS_QUERY_VERSION,
                JobQueryRequest::ReadOutput {
                    job_id,
                    stream,
                    cursor,
                    max_bytes,
                },
            )
            .await?
        {
            JobQueryResponse::Output(chunk) => Ok(chunk),
            _ => Err(ClientCoreError::Protocol("expected job output response")),
        }
    }

    /// Waits up to `timeout_ms` for a job to finish without cancelling or detaching it.
    ///
    /// Returns `(summary, timed_out)`.
    ///
    /// # Errors
    /// Returns [`ClientCoreError`] on unknown/foreign job, transport, or protocol errors.
    pub async fn wait_job(
        &mut self,
        job_id: JobId,
        timeout_ms: Option<u64>,
    ) -> Result<(JobSummary, bool), ClientCoreError<C::Error>> {
        match self
            .invoke_jobs_op(
                JOBS_CONTROL_CONTRACT,
                JOBS_CONTROL_VERSION,
                JobControlRequest::Wait { job_id, timeout_ms },
            )
            .await?
        {
            JobControlResponse::Waited { job, timed_out } => Ok((job, timed_out)),
            _ => Err(ClientCoreError::Protocol("expected job wait response")),
        }
    }

    /// Requests idempotent cancellation of a job in the attached session.
    ///
    /// # Errors
    /// Returns [`ClientCoreError`] on unknown/foreign job, transport, or protocol errors.
    pub async fn cancel_job(
        &mut self,
        job_id: JobId,
    ) -> Result<JobCancelOutcome, ClientCoreError<C::Error>> {
        match self
            .invoke_jobs_op(
                JOBS_CONTROL_CONTRACT,
                JOBS_CONTROL_VERSION,
                JobControlRequest::Cancel { job_id },
            )
            .await?
        {
            JobControlResponse::Cancel(outcome) => Ok(outcome),
            _ => Err(ClientCoreError::Protocol("expected job cancel response")),
        }
    }

    /// Detaches an active foreground job in the attached session.
    ///
    /// # Errors
    /// Returns [`ClientCoreError`] on unknown/foreign job, transport, or protocol errors.
    pub async fn detach_job(
        &mut self,
        job_id: JobId,
    ) -> Result<JobDetachOutcome, ClientCoreError<C::Error>> {
        match self
            .invoke_jobs_op(
                JOBS_CONTROL_CONTRACT,
                JOBS_CONTROL_VERSION,
                JobControlRequest::Detach { job_id },
            )
            .await?
        {
            JobControlResponse::Detach(outcome) => Ok(outcome),
            _ => Err(ClientCoreError::Protocol("expected job detach response")),
        }
    }
}
