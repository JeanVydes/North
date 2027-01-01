//! RAEP operation adapters exposing a [`JobsProvider`] as
//! `north.jobs.query@0.1.0` (`ReadOnly`) and `north.jobs.control@0.1.0` (`Mutating`, retained).

use super::{JobScope, JobsError, JobsProvider};
use crate::{
    CapabilitySet, ContractVersion, ExtensionName, Idempotency, InvocationContext, InvocationMode,
    InvocationOutcome, InvocationView, NorthDomain, OperationContract, OperationContractId,
    OperationDescriptor, OperationError, OperationHandler, OperationRegistrar, OperationSource,
    OperationSpec, ResourceKind, ResourceRef, RetentionSpec, RuntimeError, RuntimeFuture, Scope,
    ScopeCheck, SideEffect, StandardScope, SupervisedWork,
};
use north_domain::jobs::{
    JOBS_CONTROL_CONTRACT, JOBS_CONTROL_VERSION, JOBS_QUERY_CONTRACT, JOBS_QUERY_VERSION,
    JobControlRequest, JobControlResponse, JobQueryRequest, JobQueryResponse, control_input_schema,
    control_output_schema, query_input_schema, query_output_schema,
};
use std::num::{NonZeroU64, NonZeroUsize};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

fn contract_id(name: &str, version: &str) -> Result<OperationContractId, OperationError> {
    Ok(OperationContractId {
        name: ExtensionName::new(name).map_err(|_| OperationError::Unavailable)?,
        version: ContractVersion::new(version).map_err(|_| OperationError::Unavailable)?,
    })
}

fn authorize_session_op(expected: &OperationContractId, check: &ScopeCheck) -> bool {
    check.operation.as_ref() == Some(expected)
        && match (&check.scope, &check.resource) {
            (Scope::Standard(StandardScope::Discover), ResourceRef::Server) => true,
            (Scope::Extension(name), ResourceRef::Session(_)) => name == &expected.name,
            _ => false,
        }
}

fn extract_scope(
    principal: &raep_types::Principal,
    resource: &ResourceRef,
) -> Result<JobScope, RuntimeError> {
    match resource {
        ResourceRef::Session(session) => Ok(JobScope::new(principal.clone(), session.clone())),
        _ => Err(RuntimeError::NotFound),
    }
}

fn map_error(err: &JobsError) -> RuntimeError {
    match err {
        JobsError::NotFound => RuntimeError::NotFound,
        JobsError::Unsupported => RuntimeError::Unsupported,
        JobsError::TimedOut => RuntimeError::Failed {
            message: "timed out waiting for job".to_owned(),
            retryable: true,
        },
        JobsError::Cancelled => RuntimeError::Failed {
            message: "job wait cancelled".to_owned(),
            retryable: false,
        },
        JobsError::ShuttingDown => RuntimeError::Failed {
            message: "jobs provider shutting down".to_owned(),
            retryable: false,
        },
        JobsError::Unavailable => RuntimeError::Failed {
            message: "jobs provider unavailable".to_owned(),
            retryable: true,
        },
    }
}

/// Builds the [`OperationSource`] for `north.jobs.query@0.1.0` (`SideEffect::ReadOnly`).
///
/// # Errors
/// Returns [`OperationError::Unavailable`] only if the canonical contract id is invalid.
pub fn jobs_query_source(
    provider: Arc<dyn JobsProvider>,
) -> Result<Arc<dyn OperationSource>, OperationError> {
    Ok(Arc::new(JobsQuerySource {
        provider,
        id: contract_id(JOBS_QUERY_CONTRACT, JOBS_QUERY_VERSION)?,
    }))
}

/// Builds the [`OperationSource`] for `north.jobs.control@0.1.0` (`SideEffect::Mutating`).
///
/// # Errors
/// Returns [`OperationError::Unavailable`] only if the canonical contract id is invalid.
pub fn jobs_control_source(
    provider: Arc<dyn JobsProvider>,
) -> Result<Arc<dyn OperationSource>, OperationError> {
    Ok(Arc::new(JobsControlSource {
        provider,
        id: contract_id(JOBS_CONTROL_CONTRACT, JOBS_CONTROL_VERSION)?,
    }))
}

/// Contributes both `north.jobs.query@0.1.0` and `north.jobs.control@0.1.0`.
///
/// # Errors
/// Returns [`OperationError`] if either contribution fails.
pub fn contribute_jobs(
    operations: &<OperationContract as north_extension_api::ServiceContract>::Service,
    provider: Arc<dyn JobsProvider>,
) -> Result<(), OperationError> {
    operations.contribute(jobs_query_source(Arc::clone(&provider))?)?;
    operations.contribute(jobs_control_source(provider)?)?;
    Ok(())
}

struct JobsQuerySource {
    provider: Arc<dyn JobsProvider>,
    id: OperationContractId,
}

impl OperationSource for JobsQuerySource {
    fn register(&self, registrar: &mut OperationRegistrar<'_>) -> Result<(), OperationError> {
        registrar.register_read_only(JobsQueryOperation {
            provider: Arc::clone(&self.provider),
            id: self.id.clone(),
        })
    }

    fn authorize(&self, check: &ScopeCheck) -> bool {
        authorize_session_op(&self.id, check)
    }
}

struct JobsControlSource {
    provider: Arc<dyn JobsProvider>,
    id: OperationContractId,
}

impl OperationSource for JobsControlSource {
    fn register(&self, registrar: &mut OperationRegistrar<'_>) -> Result<(), OperationError> {
        let policy = RetentionSpec {
            max_bytes: NonZeroUsize::new(64 * 1024).ok_or(OperationError::Unavailable)?,
            ttl_millis: NonZeroU64::new(60_000).ok_or(OperationError::Unavailable)?,
        };
        registrar.register_retained(
            JobsControlOperation {
                provider: Arc::clone(&self.provider),
                id: self.id.clone(),
            },
            policy,
        )
    }

    fn authorize(&self, check: &ScopeCheck) -> bool {
        authorize_session_op(&self.id, check)
    }
}

struct JobsQueryOperation {
    provider: Arc<dyn JobsProvider>,
    id: OperationContractId,
}

impl OperationSpec<NorthDomain> for JobsQueryOperation {
    type Input = JobQueryRequest;
    type Output = JobQueryResponse;

    fn descriptor(&self) -> OperationDescriptor {
        OperationDescriptor {
            id: self.id.clone(),
            title: "Query authorized supervised jobs".to_owned(),
            description: None,
            input_schema: query_input_schema().into(),
            output_schema: query_output_schema().into(),
            scope: Scope::Extension(self.id.name.clone()),
            resources: vec![ResourceKind::Session],
            requires: CapabilitySet::new(),
            side_effect: SideEffect::ReadOnly,
            mode: InvocationMode::Immediate,
            idempotency: Idempotency::Natural,
        }
    }
}

impl OperationHandler<NorthDomain> for JobsQueryOperation {
    fn invoke<'a>(
        &'a self,
        context: &'a InvocationContext,
        resource: &'a ResourceRef,
        input: JobQueryRequest,
    ) -> RuntimeFuture<'a, InvocationOutcome<JobQueryResponse>> {
        Box::pin(async move {
            let scope = extract_scope(context.principal(), resource)?;
            let out = match input {
                JobQueryRequest::List { limit, active_only } => JobQueryResponse::List {
                    jobs: self
                        .provider
                        .list(&scope, limit, active_only)
                        .await
                        .map_err(|e| map_error(&e))?,
                },
                JobQueryRequest::Inspect { job_id } => JobQueryResponse::Job(
                    self.provider
                        .inspect(&scope, job_id)
                        .await
                        .map_err(|e| map_error(&e))?,
                ),
                JobQueryRequest::ReadOutput {
                    job_id,
                    stream,
                    cursor,
                    max_bytes,
                } => JobQueryResponse::Output(
                    self.provider
                        .read_output(&scope, job_id, stream, cursor, max_bytes)
                        .await
                        .map_err(|e| map_error(&e))?,
                ),
            };
            Ok(InvocationOutcome::Returned(out))
        })
    }
}

struct JobsControlOperation {
    provider: Arc<dyn JobsProvider>,
    id: OperationContractId,
}

impl OperationSpec<NorthDomain> for JobsControlOperation {
    type Input = JobControlRequest;
    type Output = JobControlResponse;

    fn descriptor(&self) -> OperationDescriptor {
        OperationDescriptor {
            id: self.id.clone(),
            title: "Control authorized supervised jobs".to_owned(),
            description: None,
            input_schema: control_input_schema().into(),
            output_schema: control_output_schema().into(),
            scope: Scope::Extension(self.id.name.clone()),
            resources: vec![ResourceKind::Session],
            requires: CapabilitySet::new(),
            side_effect: SideEffect::Mutating,
            mode: InvocationMode::Immediate,
            idempotency: Idempotency::RequestId,
        }
    }
}

impl SupervisedWork for JobsControlOperation {
    fn execute(
        &self,
        invocation: InvocationView,
        cancellation: CancellationToken,
        input: JobControlRequest,
    ) -> RuntimeFuture<'_, InvocationOutcome<JobControlResponse>> {
        Box::pin(async move {
            let scope = extract_scope(invocation.principal(), invocation.resource())?;
            let out = match input {
                JobControlRequest::Wait { job_id, timeout_ms } => {
                    let bound = timeout_ms.map(Duration::from_millis);
                    match self
                        .provider
                        .wait(&scope, job_id, bound, cancellation)
                        .await
                    {
                        Ok(job) => JobControlResponse::Waited {
                            job,
                            timed_out: false,
                        },
                        Err(JobsError::TimedOut) => {
                            let job = self
                                .provider
                                .inspect(&scope, job_id)
                                .await
                                .map_err(|e| map_error(&e))?;
                            JobControlResponse::Waited {
                                job,
                                timed_out: true,
                            }
                        }
                        Err(err) => return Err(map_error(&err)),
                    }
                }
                JobControlRequest::Cancel { job_id } => JobControlResponse::Cancel(
                    self.provider
                        .cancel(&scope, job_id)
                        .await
                        .map_err(|e| map_error(&e))?,
                ),
                JobControlRequest::Detach { job_id } => JobControlResponse::Detach(
                    self.provider
                        .detach(&scope, job_id)
                        .await
                        .map_err(|e| map_error(&e))?,
                ),
            };
            Ok(InvocationOutcome::Returned(out))
        })
    }
}
