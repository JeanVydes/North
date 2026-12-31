//! Typed wrapper for `north.shell.query@0.1.0`.

use super::connection::{ReplClient, ReplClientError};
use super::wire_events::ShellQueryResponse;
use crate::repl::state::BackgroundJobView;
use serde::Serialize;

#[derive(Serialize)]
struct ShellListInput {
    action: &'static str,
    limit: usize,
}

impl ReplClient {
    /// Queries active and retained shell/PTY jobs via `north.shell.query@0.1.0`.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on failure or denial.
    pub async fn list_shell_jobs(
        &mut self,
        limit: usize,
    ) -> Result<Vec<BackgroundJobView>, ReplClientError> {
        let out: ShellQueryResponse = self
            .invoke_sync(
                "north.shell.query",
                "0.1.0",
                ShellListInput {
                    action: "list",
                    limit,
                },
            )
            .await?;
        Ok(out
            .jobs
            .into_iter()
            .map(|job| BackgroundJobView {
                job_id: job.job_id,
                call_id: job.call_id,
                command: job.command,
                status: job.phase,
                is_pty: job
                    .mode
                    .as_deref()
                    .is_some_and(|m| m.eq_ignore_ascii_case("pty")),
            })
            .collect())
    }
}
