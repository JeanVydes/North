//! Contract tests for `north_operation_api::jobs` and `north_domain::jobs`.

use async_trait::async_trait;
use north_domain::jobs::{
    JOBS_CONTROL_CONTRACT, JOBS_CONTROL_VERSION, JOBS_QUERY_CONTRACT, JOBS_QUERY_VERSION,
    JobCancelOutcome, JobControlRequest, JobDetachOutcome, JobId, JobLifecycle, JobOutcome,
    JobOutputChunk, JobQueryRequest, JobStatus, JobSummary, OutputStream, control_input_schema,
    control_output_schema, query_input_schema, query_output_schema,
};
use north_domain::{
    ContractVersion, ExtensionName, OperationContractId, ResourceRef, Scope, SessionId,
    StandardScope,
};
use north_operation_api::jobs::{
    JobScope, JobsError, JobsProvider, jobs_control_source, jobs_query_source,
};
use north_operation_api::ScopeCheck;
use raep_types::{Principal, SubjectId};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

struct MemJobs {
    jobs: Mutex<BTreeMap<JobId, (JobScope, JobSummary, String)>>,
}

#[async_trait]
impl JobsProvider for MemJobs {
    async fn list(
        &self,
        scope: &JobScope,
        limit: Option<usize>,
        active_only: bool,
    ) -> Result<Vec<JobSummary>, JobsError> {
        let guard = self.jobs.lock().map_err(|_| JobsError::Unavailable)?;
        Ok(guard
            .values()
            .filter(|(owner, job, _)| {
                owner == scope && (!active_only || job.status != JobStatus::Finished)
            })
            .map(|(_, job, _)| job.clone())
            .take(limit.unwrap_or(64))
            .collect())
    }

    async fn inspect(&self, scope: &JobScope, job_id: JobId) -> Result<JobSummary, JobsError> {
        let guard = self.jobs.lock().map_err(|_| JobsError::Unavailable)?;
        guard
            .get(&job_id)
            .filter(|(owner, _, _)| owner == scope)
            .map(|(_, job, _)| job.clone())
            .ok_or(JobsError::NotFound)
    }

    async fn read_output(
        &self,
        scope: &JobScope,
        job_id: JobId,
        stream: Option<OutputStream>,
        cursor: u64,
        max_bytes: Option<usize>,
    ) -> Result<JobOutputChunk, JobsError> {
        let guard = self.jobs.lock().map_err(|_| JobsError::Unavailable)?;
        let (_, job, body) = guard
            .get(&job_id)
            .filter(|(owner, _, _)| owner == scope)
            .ok_or(JobsError::NotFound)?;
        let start = usize::try_from(cursor)
            .unwrap_or(body.len())
            .min(body.len());
        let cap = max_bytes
            .unwrap_or(64)
            .min(body.len().saturating_sub(start));
        let slice = body.get(start..start.saturating_add(cap)).unwrap_or("");
        Ok(JobOutputChunk {
            job_id,
            stream: stream.unwrap_or(OutputStream::Combined),
            cursor,
            next_cursor: u64::try_from(start.saturating_add(slice.len())).unwrap_or(u64::MAX),
            data: slice.to_owned(),
            gap: false,
            eof: job.status == JobStatus::Finished
                && start.saturating_add(slice.len()) >= body.len(),
        })
    }

    async fn wait(
        &self,
        scope: &JobScope,
        job_id: JobId,
        _timeout: Option<Duration>,
        _cancel: CancellationToken,
    ) -> Result<JobSummary, JobsError> {
        self.inspect(scope, job_id).await
    }

    async fn cancel(&self, scope: &JobScope, job_id: JobId) -> Result<JobCancelOutcome, JobsError> {
        let mut guard = self.jobs.lock().map_err(|_| JobsError::Unavailable)?;
        let (owner, job, _) = guard.get_mut(&job_id).ok_or(JobsError::NotFound)?;
        if owner != scope {
            return Err(JobsError::NotFound);
        }
        if job.status == JobStatus::Finished {
            return Ok(JobCancelOutcome::AlreadyFinished { job_id });
        }
        job.status = JobStatus::Finished;
        job.outcome = Some(JobOutcome::Cancelled);
        Ok(JobCancelOutcome::Signalled { job_id })
    }

    async fn detach(&self, scope: &JobScope, job_id: JobId) -> Result<JobDetachOutcome, JobsError> {
        let mut guard = self.jobs.lock().map_err(|_| JobsError::Unavailable)?;
        let (owner, job, _) = guard.get_mut(&job_id).ok_or(JobsError::NotFound)?;
        if owner != scope {
            return Err(JobsError::NotFound);
        }
        if job.status == JobStatus::Finished {
            return Ok(JobDetachOutcome::AlreadyFinished { job: job.clone() });
        }
        if job.lifecycle == JobLifecycle::Detached {
            return Ok(JobDetachOutcome::AlreadyDetached { job: job.clone() });
        }
        job.lifecycle = JobLifecycle::Detached;
        Ok(JobDetachOutcome::Detached { job: job.clone() })
    }
}

fn scope(user: &str, sess: &str) -> Result<JobScope, Box<dyn std::error::Error>> {
    Ok(JobScope::new(
        Principal {
            subject: SubjectId::new(user)?,
            tenant: None,
        },
        SessionId::new(sess)?,
    ))
}

#[test]
fn schemas_and_session_authorization_reject_foreign_scopes_and_payload_fields()
-> Result<(), Box<dyn std::error::Error>> {
    let _ = query_input_schema();
    let _ = query_output_schema();
    let _ = control_input_schema();
    let _ = control_output_schema();

    // Client payloads must reject injected `principal` or `session` fields.
    assert!(
        serde_json::from_str::<JobQueryRequest>(r#"{"action":"list","principal":"admin"}"#)
            .is_err()
    );
    assert!(
        serde_json::from_str::<JobControlRequest>(
            r#"{"action":"cancel","job_id":"00000000-0000-7000-8000-000000000001","session":"other"}"#
        )
        .is_err()
    );

    let provider: Arc<dyn JobsProvider> = Arc::new(MemJobs {
        jobs: Mutex::new(BTreeMap::new()),
    });
    let q_src = jobs_query_source(Arc::clone(&provider))?;
    let c_src = jobs_control_source(provider)?;
    let q_id = OperationContractId {
        name: ExtensionName::new(JOBS_QUERY_CONTRACT)?,
        version: ContractVersion::new(JOBS_QUERY_VERSION)?,
    };
    let c_id = OperationContractId {
        name: ExtensionName::new(JOBS_CONTROL_CONTRACT)?,
        version: ContractVersion::new(JOBS_CONTROL_VERSION)?,
    };
    let sess = SessionId::new("sess-1")?;
    assert!(q_src.authorize(&ScopeCheck {
        scope: Scope::Extension(q_id.name.clone()),
        resource: ResourceRef::Session(sess.clone()),
        operation: Some(q_id.clone()),
    }));
    assert!(!q_src.authorize(&ScopeCheck {
        scope: Scope::Extension(q_id.name.clone()),
        resource: ResourceRef::Server,
        operation: Some(q_id),
    }));
    assert!(c_src.authorize(&ScopeCheck {
        scope: Scope::Standard(StandardScope::Discover),
        resource: ResourceRef::Server,
        operation: Some(c_id),
    }));
    Ok(())
}

fn block_on<F: std::future::Future>(fut: F) -> Result<F::Output, &'static str> {
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let mut pinned = std::pin::pin!(fut);
    match pinned.as_mut().poll(&mut cx) {
        std::task::Poll::Ready(out) => Ok(out),
        std::task::Poll::Pending => Err("test future unexpectedly pending"),
    }
}

#[test]
fn lifecycle_and_status_stay_independent_under_scope_isolation()
-> Result<(), Box<dyn std::error::Error>> {
    block_on(async {
        let s1 = scope("alice", "s1")?;
        let s2 = scope("alice", "s2")?;
        let id = JobId::generate();
        let job = JobSummary {
            id,
            execution_id: None,
            call_id: None,
            label: "task".to_owned(),
            lifecycle: JobLifecycle::Background,
            status: JobStatus::Finished,
            outcome: Some(JobOutcome::Succeeded),
            elapsed_ms: 15,
            output_bytes: 5,
            output_truncated: false,
            interactive: false,
        };
        let mut map = BTreeMap::new();
        map.insert(id, (s1.clone(), job, "hello".to_owned()));
        let provider = MemJobs {
            jobs: Mutex::new(map),
        };
        assert_eq!(provider.list(&s1, None, false).await?.len(), 1);
        assert_eq!(provider.list(&s1, None, true).await?.len(), 0);
        assert_eq!(provider.list(&s2, None, false).await?.len(), 0);
        assert_eq!(provider.inspect(&s2, id).await, Err(JobsError::NotFound));
        assert_eq!(provider.cancel(&s2, id).await, Err(JobsError::NotFound));
        assert_eq!(
            provider.read_output(&s2, id, None, 0, Some(10)).await,
            Err(JobsError::NotFound)
        );
        let chunk = provider.read_output(&s1, id, None, 0, Some(3)).await?;
        assert_eq!(
            (chunk.data.as_str(), chunk.next_cursor, chunk.eof),
            ("hel", 3, false)
        );
        Ok::<(), Box<dyn std::error::Error>>(())
    })?
}
