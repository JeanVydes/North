//! Platform- and extension-agnostic contract for supervised Jobs.
//!
//! Defines typed identities, lifecycle modalities, effective states, terminal
//! outcomes, and re-exports wire DTOs for `north.jobs.query@0.1.0` and
//! `north.jobs.control@0.1.0`.
//!
//! Key invariants:
//! - [`JobId`] is strictly distinct from [`ExecutionId`]. A job may optionally
//!   record an originating `execution_id` and `call_id`, never conflating them.
//! - [`JobLifecycle`] (execution modality: `foreground`, `background`, `detached`)
//!   is strictly distinct from [`JobStatus`] (effective state: `running`,
//!   `cancelling`, `finished`). A `background` or `detached` job can be `finished`;
//!   a `foreground` job can be `running` or `finished`.
//! - `Detached` does **not** imply durable persistence across host restarts:
//!   detached jobs stay scoped to their owning `(principal, session)`, remain
//!   subject to host supervision, concurrency/retention limits, and orderly
//!   shutdown, and may be re-observed after client disconnect/reattach within
//!   the same session while the host remains alive.
//! - Authorization scope (`principal`, `session`) is **never** carried in client
//!   payloads; hosts derive it strictly from authenticated RAEP context.

#![expect(
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "Schemars generates the wire schema for typed boundary DTOs"
)]

mod protocol;

pub use protocol::{
    JobCancelOutcome, JobControlRequest, JobControlResponse, JobDetachOutcome, JobOutputChunk,
    JobQueryRequest, JobQueryResponse, control_input_schema, control_output_schema,
    query_input_schema, query_output_schema,
};

use norte_core::CallId;
use raep_types::ExecutionId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use thiserror::Error;
use uuid::Uuid;

/// Exact public operation name of read-only job queries.
pub const JOBS_QUERY_CONTRACT: &str = "north.jobs.query";
/// Exact public version of read-only job queries.
pub const JOBS_QUERY_VERSION: &str = "0.1.0";
/// Exact public operation name of job control operations.
pub const JOBS_CONTROL_CONTRACT: &str = "north.jobs.control";
/// Exact public version of job control operations.
pub const JOBS_CONTROL_VERSION: &str = "0.1.0";

/// Parse error returned when decoding a [`JobId`] string.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("invalid job id")]
pub struct JobIdError;

/// Stable unique identity of one supervised job (distinct from [`ExecutionId`]).
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(try_from = "String", into = "String")]
pub struct JobId(#[schemars(with = "String")] Uuid);

impl JobId {
    /// Allocates a fresh time-ordered job identifier (`UUIDv7`).
    #[must_use]
    pub fn generate() -> Self {
        Self(Uuid::now_v7())
    }

    /// Wraps an existing UUID as a [`JobId`].
    #[must_use]
    pub const fn from_uuid(id: Uuid) -> Self {
        Self(id)
    }

    /// Returns the underlying UUID.
    #[must_use]
    pub const fn as_uuid(self) -> Uuid {
        self.0
    }
}

impl fmt::Display for JobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for JobId {
    type Err = JobIdError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(value).map(Self).map_err(|_| JobIdError)
    }
}

impl TryFrom<String> for JobId {
    type Error = JobIdError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::from_str(&value)
    }
}

impl From<JobId> for String {
    fn from(value: JobId) -> Self {
        value.0.to_string()
    }
}

/// Execution modality requested for a job (independent of [`JobStatus`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobLifecycle {
    /// Initiating interaction actively awaits completion.
    Foreground,
    /// Initiating interaction continues while the job stays observable in-session.
    Background,
    /// May outlive the initiating turn or client disconnect (never host restart).
    Detached,
}

/// Effective runtime state of a job (independent of [`JobLifecycle`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    /// Job is currently active.
    Running,
    /// Cancellation was requested and terminal settlement is pending.
    Cancelling,
    /// Job has reached a terminal state (see `outcome`).
    Finished,
}

/// Terminal outcome recorded when [`JobStatus::Finished`] is reached.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum JobOutcome {
    /// Completed successfully.
    Succeeded,
    /// Completed abnormally or exited non-zero.
    Failed {
        /// Optional exit/status code.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<i32>,
        /// Optional terminating signal number.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signal: Option<i32>,
        /// Optional bounded diagnostic reason.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Terminated in response to explicit cancellation.
    Cancelled,
    /// Terminated because its execution time bound elapsed.
    TimedOut,
    /// Terminated by orderly host shutdown.
    HostShutdown,
}

/// Logical output stream channel exposed by a job.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OutputStream {
    /// Combined single ordered stream (e.g. interactive terminal or merged output).
    #[default]
    Combined,
    /// Primary output stream (e.g. stdout).
    Primary,
    /// Secondary diagnostic stream (e.g. stderr).
    Secondary,
}

/// Lightweight, presentation-agnostic snapshot of one supervised job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobSummary {
    /// Unique job identifier (never interchangeable with `execution_id`).
    pub id: JobId,
    /// Optional originating host execution identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_id: Option<ExecutionId>,
    /// Optional originating native tool-call identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<String>")]
    pub call_id: Option<CallId>,
    /// Bounded human-readable label describing the job.
    #[serde(default)]
    pub label: String,
    /// Execution modality (`foreground`, `background`, `detached`).
    pub lifecycle: JobLifecycle,
    /// Effective runtime state (`running`, `cancelling`, `finished`).
    pub status: JobStatus,
    /// Terminal outcome when `status == JobStatus::Finished`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<JobOutcome>,
    /// Elapsed wall-clock milliseconds since start.
    pub elapsed_ms: u64,
    /// Total output bytes observed so far.
    pub output_bytes: u64,
    /// Whether retained output was truncated or bounded.
    pub output_truncated: bool,
    /// Whether the job accepts interactive input (opaque to non-interactive clients).
    #[serde(default)]
    pub interactive: bool,
}
