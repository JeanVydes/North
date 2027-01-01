//! Request/response wire DTOs and JSON Schemas for `north.jobs.query@0.1.0` and
//! `north.jobs.control@0.1.0`.

#![expect(
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "Schemars generates the wire schema for typed boundary DTOs"
)]

use super::{JobId, JobSummary, OutputStream};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Bounded incremental output slice read from a job starting at `cursor`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobOutputChunk {
    /// Target job identifier.
    pub job_id: JobId,
    /// Stream channel read.
    pub stream: OutputStream,
    /// Requested starting byte offset.
    pub cursor: u64,
    /// Offset to supply on the next incremental read.
    pub next_cursor: u64,
    /// Bounded UTF-8 (lossy) output slice.
    pub data: String,
    /// `true` when bytes between `cursor` and the returned slice were evicted/truncated.
    pub gap: bool,
    /// `true` when the job reached EOF on this stream.
    pub eof: bool,
}

/// Read-only query payload for `north.jobs.query@0.1.0`.
///
/// Never carries `principal` or `session`; scope comes solely from RAEP auth.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum JobQueryRequest {
    /// Lists authorized jobs in the caller's session newest-first.
    List {
        /// Optional maximum entries returned (clamped to host bounds).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
        /// When `true`, omits finished jobs.
        #[serde(default)]
        active_only: bool,
    },
    /// Returns the snapshot for one authorized job.
    Inspect {
        /// Target job ID.
        job_id: JobId,
    },
    /// Reads bounded output incrementally from `cursor`.
    ReadOutput {
        /// Target job ID.
        job_id: JobId,
        /// Optional stream selection (provider picks default when omitted).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stream: Option<OutputStream>,
        /// Absolute starting byte offset.
        #[serde(default)]
        cursor: u64,
        /// Optional byte ceiling (clamped to host bounds).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_bytes: Option<usize>,
    },
}

/// Response returned by `north.jobs.query@0.1.0`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JobQueryResponse {
    /// Bounded list of authorized job summaries.
    List {
        /// Authorized jobs newest-first.
        jobs: Vec<JobSummary>,
    },
    /// Single authorized job summary.
    Job(JobSummary),
    /// Incremental output slice.
    Output(JobOutputChunk),
}

/// Mutating/waiting control payload for `north.jobs.control@0.1.0`.
///
/// Never carries `principal` or `session`; scope comes solely from RAEP auth.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum JobControlRequest {
    /// Waits up to `timeout_ms` for a job to finish without cancelling or detaching it.
    Wait {
        /// Target job ID.
        job_id: JobId,
        /// Optional bounded wait duration in milliseconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_ms: Option<u64>,
    },
    /// Requests idempotent cancellation of a running job.
    Cancel {
        /// Target job ID.
        job_id: JobId,
    },
    /// Detaches an active foreground job so it keeps running under host supervision.
    Detach {
        /// Target job ID.
        job_id: JobId,
    },
}

/// Outcome of cancelling a job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum JobCancelOutcome {
    /// Cancellation signal was delivered to the job.
    Signalled {
        /// Target job ID.
        job_id: JobId,
    },
    /// Job had already settled before cancellation arrived.
    AlreadyFinished {
        /// Target job ID.
        job_id: JobId,
    },
}

/// Outcome of detaching a job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum JobDetachOutcome {
    /// Job transitioned to detached mode and keeps running.
    Detached {
        /// Snapshot captured at detach time.
        job: JobSummary,
    },
    /// Job was already detached or backgrounded.
    AlreadyDetached {
        /// Current snapshot.
        job: JobSummary,
    },
    /// Job finished before detach won the race.
    AlreadyFinished {
        /// Terminal snapshot.
        job: JobSummary,
    },
}

/// Response returned by `north.jobs.control@0.1.0`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JobControlResponse {
    /// Result of waiting for a job to reach terminal state.
    Waited {
        /// Latest job snapshot.
        job: JobSummary,
        /// `true` when the bounded wait expired while the job remained active.
        timed_out: bool,
    },
    /// Outcome of a cancel request.
    Cancel(JobCancelOutcome),
    /// Outcome of a detach request.
    Detach(JobDetachOutcome),
}

/// Draft 2020-12 JSON Schema of `north.jobs.query@0.1.0` input.
#[must_use]
pub fn query_input_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<JobQueryRequest>()
}

/// Draft 2020-12 JSON Schema of `north.jobs.query@0.1.0` output.
#[must_use]
pub fn query_output_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<JobQueryResponse>()
}

/// Draft 2020-12 JSON Schema of `north.jobs.control@0.1.0` input.
#[must_use]
pub fn control_input_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<JobControlRequest>()
}

/// Draft 2020-12 JSON Schema of `north.jobs.control@0.1.0` output.
#[must_use]
pub fn control_output_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<JobControlResponse>()
}
