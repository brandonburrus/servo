//! How a background job is rendered in command output and `/jobs`.

use servo_agent_sdk::without_escapes;

use crate::manager::{Listed, Record, now_ms};

/// A reconciled job row, with every user-supplied or host-supplied text
/// safe-rendered and redacted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    id: String,
    name: String,
    status: String,
    age: String,
    log_bytes: u64,
    truncated: bool,
}

impl Row {
    pub(crate) fn from_listed(
        listed: &Listed,
        now: u64,
        redact: &(dyn Fn(&str) -> String + Send + Sync),
    ) -> Self {
        let record = &listed.record;
        let name = record
            .name
            .as_deref()
            .map(|name| cell(name, redact))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "-".to_owned());
        Self {
            id: cell(&record.id, redact),
            name,
            status: status_label_with(record, redact),
            age: format_age(now.saturating_sub(record.started_at_ms) / 1000),
            log_bytes: listed.log_bytes,
            truncated: record.truncated,
        }
    }

    /// One line for the `job list` command: fields separated by tabs.
    pub(crate) fn plain_line(&self) -> String {
        let mut fields = vec![
            self.id.clone(),
            self.name.clone(),
            self.status.clone(),
            self.age.clone(),
            format!("{} bytes", self.log_bytes),
        ];
        if self.truncated {
            fields.push("truncated".to_owned());
        }
        fields.join("\t")
    }

    /// One row of the `/jobs` Markdown table.
    pub(crate) fn markdown_row(&self) -> String {
        let log = format!("{} bytes", self.log_bytes);
        let mut notes = Vec::new();
        if self.truncated {
            notes.push("truncated".to_owned());
        }
        let notes = if notes.is_empty() {
            "-".to_owned()
        } else {
            notes.join("; ")
        };
        format!(
            "| `{}` | {} | {} | {} | {} | {} |",
            escape_pipe(&self.id),
            escape_pipe(&self.name),
            escape_pipe(&self.status),
            escape_pipe(&self.age),
            escape_pipe(&log),
            escape_pipe(&notes)
        )
    }
}

/// The header and divider of the `/jobs` Markdown table.
pub(crate) const MARKDOWN_HEADER: &str =
    "| ID | Name | Status | Age | Log | Notes |\n|---|---|---|---|---|---|";

/// The status word `job list`, `job wake`, and `job kill` print.
#[cfg(test)]
fn status_label(record: &Record) -> String {
    status_label_with(record, &|text| text.to_owned())
}

/// The status word with a redactor applied to an unverified reason.
pub(crate) fn status_label_with(
    record: &Record,
    redact: &(dyn Fn(&str) -> String + Send + Sync),
) -> String {
    if let Some(reason) = &record.unverified {
        let reason = cell(reason, redact);
        return if reason.is_empty() {
            "unverified".to_owned()
        } else {
            format!("unverified: {reason}")
        };
    }
    match record.status {
        crate::manager::JobStatus::Running => "running".to_owned(),
        crate::manager::JobStatus::Exited => {
            format!("exited {}", record.exit_code.unwrap_or(-1))
        }
        crate::manager::JobStatus::Killed => "killed".to_owned(),
    }
}

/// A job's age as the largest whole unit: `0s`, `12s`, `3m`, `4h`, `2d`.
pub(crate) fn format_age(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 60 * 60 {
        format!("{}m", seconds / 60)
    } else if seconds < 60 * 60 * 24 {
        format!("{}h", seconds / (60 * 60))
    } else {
        format!("{}d", seconds / (60 * 60 * 24))
    }
}

pub(crate) fn render_rows(
    listed: &[Listed],
    redact: &(dyn Fn(&str) -> String + Send + Sync),
) -> Vec<Row> {
    let now = now_ms();
    listed
        .iter()
        .map(|job| Row::from_listed(job, now, redact))
        .collect()
}

pub(crate) fn safe_text(raw: &str, redact: &(dyn Fn(&str) -> String + Send + Sync)) -> String {
    cell(raw, redact)
}

/// Safe-render a metadata field to one line, then redact it. Metadata fields
/// that came from a user or the host must not carry terminal controls or break
/// the tab-separated or Markdown layout.
fn cell(raw: &str, redact: &dyn Fn(&str) -> String) -> String {
    let safe = without_escapes(raw);
    let redacted = redact(&safe);
    redacted
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn escape_pipe(text: &str) -> String {
    text.replace('|', "\\|")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::{JobStatus, Listed};

    fn listed(record: Record) -> Listed {
        Listed {
            record,
            log_bytes: 42,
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
        assert_eq!(fields[3], "15s");
        assert_eq!(fields[4], "42 bytes");
        assert_eq!(fields[5], "truncated");
    }

    #[test]
    fn a_row_without_name_or_notes_stays_minimal() {
        let job = record(JobStatus::Running);
        let row = Row::from_listed(&listed(job), 10_000, &|s| s.to_owned());
        assert_eq!(row.plain_line(), "1\t-\trunning\t0s\t42 bytes");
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
}
