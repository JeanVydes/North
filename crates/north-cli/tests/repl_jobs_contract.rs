//! Verifies REPL job slash commands and typed `north_domain::jobs` decoupling.

use north_cli::repl::command::{SlashCommand, command_items, parse_slash_command};
use north_domain::jobs::{JobId, JobLifecycle, JobOutcome, JobStatus, JobSummary};

#[test]
fn job_slash_commands_parse_strictly() -> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(parse_slash_command("/jobs")?, Some(SlashCommand::JobsList));
    assert!(parse_slash_command("/jobs extra").is_err());

    let id = JobId::generate().to_string();
    assert_eq!(
        parse_slash_command(&format!("/job {id}"))?,
        Some(SlashCommand::JobInspect(id.clone()))
    );
    assert_eq!(
        parse_slash_command(&format!("/wait {id}"))?,
        Some(SlashCommand::JobWait {
            id: id.clone(),
            timeout_ms: None
        })
    );
    assert_eq!(
        parse_slash_command(&format!("/wait {id} 5000"))?,
        Some(SlashCommand::JobWait {
            id: id.clone(),
            timeout_ms: Some(5000)
        })
    );
    assert_eq!(
        parse_slash_command(&format!("/fg {id} 250"))?,
        Some(SlashCommand::JobWait {
            id: id.clone(),
            timeout_ms: Some(250)
        })
    );
    assert!(parse_slash_command(&format!("/wait {id} abc")).is_err());
    assert_eq!(
        parse_slash_command(&format!("/kill {id}"))?,
        Some(SlashCommand::JobKill(id.clone()))
    );
    assert_eq!(
        parse_slash_command(&format!("/bg {id}"))?,
        Some(SlashCommand::JobDetach(id))
    );
    assert!(parse_slash_command("/kill").is_err());
    assert!(parse_slash_command("/bg").is_err());

    let names: Vec<&str> = command_items().iter().map(|i| i.name).collect();
    for expected in ["/jobs", "/job", "/wait", "/kill", "/bg", "/fg"] {
        assert!(names.contains(&expected), "missing {expected} in catalog");
    }
    Ok(())
}

#[test]
fn repl_uses_typed_job_summary_distinct_from_lifecycle() {
    let summary = JobSummary {
        id: JobId::generate(),
        execution_id: None,
        call_id: None,
        label: "build".to_owned(),
        lifecycle: JobLifecycle::Detached,
        status: JobStatus::Finished,
        outcome: Some(JobOutcome::Succeeded),
        elapsed_ms: 100,
        output_bytes: 2048,
        output_truncated: false,
        interactive: false,
    };
    assert_eq!(summary.lifecycle, JobLifecycle::Detached);
    assert_eq!(summary.status, JobStatus::Finished);
    assert_eq!(summary.outcome, Some(JobOutcome::Succeeded));
}
