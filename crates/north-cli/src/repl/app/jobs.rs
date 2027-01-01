//! Presentation-layer REPL handlers for `/jobs`, `/job`, `/wait`, `/kill`, `/bg`, and `/fg`.
//!
//! Consumes strictly the platform-agnostic `north_domain::jobs` contract via
//! `ReplClient` — zero Shell operation names, DTOs, or process internals.

use crate::repl::client::ReplClient;
use crate::repl::state::{
    ActiveOverlay, JobLifecycle, JobStatus, JobSummary, MessageVisibility, ReplState,
    TranscriptEntry, TranscriptRole,
};
use north_domain::jobs::{JobCancelOutcome, JobDetachOutcome, JobId};
use std::fmt::Write as _;
use std::str::FromStr;

fn parse_job_id(state: &mut ReplState, raw: &str) -> Option<JobId> {
    let trimmed = raw.trim();
    if let Ok(id) = JobId::from_str(trimmed) {
        return Some(id);
    }
    // Allow unambiguous prefix match against currently observed session jobs.
    let mut matches = state
        .jobs
        .iter()
        .filter(|job| job.id.to_string().starts_with(trimmed));
    let first = matches.next().map(|job| job.id);
    if first.is_some() && matches.next().is_none() {
        return first;
    }
    state.set_toast(format!("invalid or ambiguous job id '{trimmed}'"));
    None
}

fn format_job_line(job: &JobSummary) -> String {
    let mode = match job.lifecycle {
        JobLifecycle::Foreground => "fg",
        JobLifecycle::Background => "bg",
        JobLifecycle::Detached => "detached",
    };
    let status = match job.status {
        JobStatus::Running => "running",
        JobStatus::Cancelling => "cancelling",
        JobStatus::Finished => "finished",
    };
    let interactive = if job.interactive { "/interactive" } else { "" };
    format!(
        "{} [{mode}/{status}{interactive}] {} ({}ms, {}B)",
        job.id, job.label, job.elapsed_ms, job.output_bytes
    )
}

/// Refreshes and lists authorized jobs for the active session.
pub(super) async fn handle_list_jobs(client: &mut Option<ReplClient>, state: &mut ReplState) {
    let Some(conn) = client.as_mut() else {
        state.set_toast("not connected");
        return;
    };
    match conn.list_jobs(Some(32), false).await {
        Ok(jobs) => {
            state.jobs.clone_from(&jobs);
            let body = if jobs.is_empty() {
                "no jobs in active session".to_owned()
            } else {
                let mut text = String::new();
                for job in &jobs {
                    let _ = writeln!(text, "{}", format_job_line(job));
                }
                text
            };
            state.push_local_notice(TranscriptEntry {
                id: format!("jobs-{}", state.transcript.len()),
                role: TranscriptRole::System,
                visibility: MessageVisibility::UserVisible,
                text: body,
                reasoning: Vec::new(),
                tool_call_ids: Vec::new(),
            });
        }
        Err(err) => state.set_toast(format!("jobs failed: {err}")),
    }
}

/// Inspects one authorized job and displays a bounded incremental output preview.
pub(super) async fn handle_inspect_job(
    client: &mut Option<ReplClient>,
    state: &mut ReplState,
    raw_id: &str,
) {
    let Some(id) = parse_job_id(state, raw_id) else {
        return;
    };
    let Some(conn) = client.as_mut() else {
        state.set_toast("not connected");
        return;
    };
    match conn.inspect_job(id).await {
        Ok(job) => {
            let mut body = format_job_line(&job);
            if let Ok(chunk) = conn.read_job_output(id, None, 0, Some(4096)).await
                && !chunk.data.is_empty()
            {
                let gap = if chunk.gap { " [gap]" } else { "" };
                let eof = if chunk.eof { " [eof]" } else { "" };
                let _ = write!(body, "\n--- output{gap}{eof} ---\n{}", chunk.data);
            }
            state.overlay = ActiveOverlay::Notice {
                title: format!("Job {id}"),
                message: body,
            };
        }
        Err(err) => state.set_toast(format!("job inspect failed: {err}")),
    }
}

/// Waits up to `timeout_ms` for a job to settle without cancelling or detaching it.
pub(super) async fn handle_wait_job(
    client: &mut Option<ReplClient>,
    state: &mut ReplState,
    raw_id: &str,
    timeout_ms: Option<u64>,
) {
    let Some(id) = parse_job_id(state, raw_id) else {
        return;
    };
    let Some(conn) = client.as_mut() else {
        state.set_toast("not connected");
        return;
    };
    match conn.wait_job(id, timeout_ms).await {
        Ok((job, timed_out)) => {
            let prefix = if timed_out {
                "wait timed out"
            } else {
                "job settled"
            };
            state.set_toast(format!("{prefix}: {}", format_job_line(&job)));
            if let Ok(jobs) = conn.list_jobs(Some(16), false).await {
                state.jobs = jobs;
            }
        }
        Err(err) => state.set_toast(format!("wait failed: {err}")),
    }
}

/// Requests idempotent cancellation of a job in the active session.
pub(super) async fn handle_kill_job(
    client: &mut Option<ReplClient>,
    state: &mut ReplState,
    raw_id: &str,
) {
    let Some(id) = parse_job_id(state, raw_id) else {
        return;
    };
    let Some(conn) = client.as_mut() else {
        state.set_toast("not connected");
        return;
    };
    match conn.cancel_job(id).await {
        Ok(JobCancelOutcome::Signalled { job_id }) => {
            state.set_toast(format!("cancellation signalled for job {job_id}"));
        }
        Ok(JobCancelOutcome::AlreadyFinished { job_id }) => {
            state.set_toast(format!("job {job_id} already finished"));
        }
        Err(err) => state.set_toast(format!("kill failed: {err}")),
    }
}

/// Detaches an active foreground job so it keeps running inside the session.
pub(super) async fn handle_detach_job(
    client: &mut Option<ReplClient>,
    state: &mut ReplState,
    raw_id: &str,
) {
    let Some(id) = parse_job_id(state, raw_id) else {
        return;
    };
    let Some(conn) = client.as_mut() else {
        state.set_toast("not connected");
        return;
    };
    match conn.detach_job(id).await {
        Ok(JobDetachOutcome::Detached { job }) => {
            state.set_toast(format!("detached {}", format_job_line(&job)));
        }
        Ok(JobDetachOutcome::AlreadyDetached { job }) => {
            state.set_toast(format!("already detached {}", format_job_line(&job)));
        }
        Ok(JobDetachOutcome::AlreadyFinished { job }) => {
            state.set_toast(format!("already finished {}", format_job_line(&job)));
        }
        Err(err) => state.set_toast(format!("detach failed: {err}")),
    }
}
