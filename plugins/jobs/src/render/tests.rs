use super::*;
use crate::manager::{JobStatus, Listed};

fn listed(record: Record) -> Listed {
    Listed {
        record,
        log_bytes: 42,
        log: None,
    }
}

fn record(status: JobStatus) -> Record {
    Record {
        id: "1".to_owned(),
        name: None,
        argv: vec![],
        started_at_ms: 10_000,
        ended_at_ms: None,
        status,
        truncated: false,
        exit_code: None,
        signal: None,
        unverified: None,
        listen: Vec::new(),
        reason: None,
    }
}

#[test]
fn ages_use_the_largest_whole_unit() {
    assert_eq!(format_age(0), "0s");
    assert_eq!(format_age(59), "59s");
    assert_eq!(format_age(60), "1m");
    assert_eq!(format_age(3599), "59m");
    assert_eq!(format_age(3600), "1h");
    assert_eq!(format_age(86_399), "23h");
    assert_eq!(format_age(86_400), "1d");
}

#[test]
fn status_words_cover_running_exited_and_killed() {
    assert_eq!(status_label(&record(JobStatus::Running)), "running");
    let mut exited = record(JobStatus::Exited);
    exited.exit_code = Some(3);
    assert_eq!(status_label(&exited), "exited 3");
    assert_eq!(status_label(&record(JobStatus::Killed)), "killed");
}

#[test]
fn unverified_reason_takes_precedence_over_stored_status() {
    for status in [JobStatus::Running, JobStatus::Exited, JobStatus::Killed] {
        let mut job = record(status);
        job.exit_code = Some(0);
        job.unverified = Some("guard remains".to_owned());
        let label = status_label(&job);
        assert_eq!(label, "unverified: guard remains");
        let row = Row::from_listed(&listed(job), 10_000, &|s| s.to_owned());
        assert_eq!(row.status, "unverified: guard remains");
        assert!(!row.plain_line().contains("exited"));
        assert!(!row.plain_line().contains("killed"));
    }
}

#[test]
fn status_label_without_a_reason_is_unverified() {
    let mut job = record(JobStatus::Exited);
    job.unverified = Some(String::new());
    assert_eq!(status_label(&job), "unverified");
    job.unverified = Some("guard\nremains\u{1b}[31m".to_owned());
    let label = status_label(&job);
    assert_eq!(label, "unverified: guard remains");
    assert!(!label.contains('\n'));
    assert!(!label.contains('\u{1b}'));
}

#[test]
fn plain_rows_name_the_job_status_age_log_and_markers() {
    let id = |s: &str| s.to_owned();
    let mut job = record(JobStatus::Exited);
    job.name = Some("build".to_owned());
    job.exit_code = Some(0);
    job.started_at_ms = 10_000;
    job.truncated = true;
    job.unverified = Some("guard remains".to_owned());
    let row = Row::from_listed(&listed(job), 25_000, &id);
    let line = row.plain_line();
    let fields: Vec<_> = line.split('\t').collect();
    assert_eq!(fields[0], "1");
    assert_eq!(fields[1], "build");
    assert_eq!(fields[2], "unverified: guard remains");
    assert_eq!(fields[3], "command");
    assert_eq!(fields[4], "15s");
    assert_eq!(fields[5], "42 bytes");
    assert_eq!(fields[6], "truncated");
}

#[test]
fn a_row_without_name_or_notes_stays_minimal() {
    let job = record(JobStatus::Running);
    let row = Row::from_listed(&listed(job), 10_000, &|s| s.to_owned());
    assert_eq!(row.plain_line(), "1\t-\trunning\tcommand\t0s\t42 bytes");
}

#[test]
fn text_is_safe_rendered_redacted_and_one_line() {
    let mut job = record(JobStatus::Running);
    job.name = Some("\u{1b}[31msecret\u{1b}[0m\nnext".to_owned());
    job.unverified = Some("token=abc".to_owned());
    let redact = |text: &str| text.replace("abc", "[redacted]");
    let row = Row::from_listed(&listed(job), 10_000, &redact);
    assert_eq!(row.name, "secret next");
    assert_eq!(row.status, "unverified: token=[redacted]");
    assert!(!row.plain_line().contains("abc"));
    assert!(!row.plain_line().contains('\u{1b}'));
    assert!(!row.plain_line().contains('\n'));
}

#[test]
fn markdown_rows_escape_pipes_and_render_markers() {
    let mut job = record(JobStatus::Killed);
    job.name = Some("a|b".to_owned());
    job.truncated = true;
    job.unverified = Some("why".to_owned());
    let row = Row::from_listed(&listed(job), 10_000, &|s| s.to_owned());
    let line = row.markdown_row();
    assert!(line.contains("| `1` | a\\|b | unverified: why | 0s | 42 bytes | truncated |"));
    assert!(MARKDOWN_HEADER.contains("| ID | Name | Status | Age | Log | Notes |"));
}

#[test]
fn an_agent_row_has_its_label_kind_and_state_and_no_log() {
    let agent = BackgroundEntry::agent("3", "parser", AgentState::Running, 10_000, None);
    let row = Row::from_agent(&agent, AgentState::Running, 22_000, &|s| s.to_owned());
    assert_eq!(row.plain_line(), "3\tparser\trunning\tagent\t12s");
    assert_eq!(
        row.markdown_row(),
        "| `3` | parser | running | 12s | - | - |"
    );

    let marked = agent.with_note(Some("read-only (not enforced)".to_owned()));
    let row = Row::from_agent(&marked, AgentState::Running, 22_000, &|s| s.to_owned());
    assert_eq!(
        row.plain_line(),
        "3\tparser\trunning\tagent\t12s\tread-only (not enforced)"
    );
    assert!(
        row.markdown_row()
            .ends_with("| - | read-only (not enforced) |")
    );
}

#[test]
fn an_agents_label_is_safe_rendered_and_redacted_and_an_empty_one_is_a_dash() {
    let redact = |text: &str| text.replace("abc", "[redacted]");
    let label = |label: &str| {
        let agent = BackgroundEntry::agent("3", label, AgentState::Failed, 0, Some(5));
        Row::from_agent(&agent, AgentState::Failed, 0, &redact).name
    };
    assert_eq!(label("\u{1b}[31mabc\u{1b}[0m\nnext"), "[redacted] next");
    assert_eq!(label(""), "-");
}
