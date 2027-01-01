//! How a background job is rendered in command output and `/jobs`.

use servo_agent_plugin_sdk::{
    AgentState, BackgroundEntry, BackgroundEntryState, BackgroundKind, Result, without_escapes,
};

use crate::agents;
use crate::manager::{self, Host, Listed, Record, natural_cmp, now_ms};

/// A job or agent row, with every user-supplied or host-supplied text
/// safe-rendered and redacted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    id: String,
    name: String,
    status: String,
    kind: BackgroundKind,
    age: String,
    /// Absent for an agent, which has no log.
    log_bytes: Option<u64>,
    truncated: bool,
    note: Option<String>,
    excluded: bool,
    wake_armed: bool,
}

impl Row {
    pub(crate) fn from_listed(
        listed: &Listed,
        now: u64,
        redact: &(dyn Fn(&str) -> String + Send + Sync),
    ) -> Self {
        let record = &listed.record;
        Self {
            id: cell(&record.id, redact),
            name: name_cell(record.name.as_deref(), redact),
            status: status_label_with(record, redact),
            kind: BackgroundKind::Command,
            age: format_age(now.saturating_sub(record.started_at_ms) / 1000),
            log_bytes: Some(listed.log_bytes),
            truncated: record.truncated,
            note: None,
            excluded: false,
            wake_armed: false,
        }
    }

    pub(crate) fn from_agent(
        agent: &BackgroundEntry,
        state: AgentState,
        now: u64,
        redact: &(dyn Fn(&str) -> String + Send + Sync),
    ) -> Self {
        Self {
            id: cell(&agent.id, redact),
            name: name_cell(agent.label.as_deref(), redact),
            status: state.to_string(),
            kind: BackgroundKind::Agent,
            age: format_age(now.saturating_sub(agent.started_at_ms) / 1000),
            log_bytes: None,
            truncated: false,
            note: agent.note.as_deref().map(|note| cell(note, redact)),
            excluded: false,
            wake_armed: false,
        }
    }

    pub(crate) fn from_run(
        run: &BackgroundEntry,
        now: u64,
        redact: &(dyn Fn(&str) -> String + Send + Sync),
    ) -> Self {
        let status = match &run.state {
            BackgroundEntryState::Workflow(state) => state.to_string(),
            _ => "running".to_owned(),
        };
        Self {
            id: cell(&run.id, redact),
            name: name_cell(run.label.as_deref(), redact),
            status,
            kind: BackgroundKind::Workflow,
            age: format_age(now.saturating_sub(run.started_at_ms) / 1000),
            log_bytes: None,
            truncated: false,
            note: run.note.as_deref().map(|note| cell(note, redact)),
            excluded: false,
            wake_armed: false,
        }
    }

    /// One line for the `job list` command: fields separated by tabs.
    pub(crate) fn plain_line(&self) -> String {
        let mut fields = vec![
            self.id.clone(),
            self.name.clone(),
            self.status.clone(),
            self.kind.as_str().to_owned(),
            self.age.clone(),
        ];
        if let Some(bytes) = self.log_bytes {
            fields.push(format!("{bytes} bytes"));
        }
        if self.truncated {
            fields.push("truncated".to_owned());
        }
        fields.extend(self.note.clone());
        if self.excluded {
            fields.push("excluded".to_owned());
        }
        if self.wake_armed {
            fields.push("wake armed".to_owned());
        }
        fields.join("\t")
    }

    /// One row of the `/jobs` Markdown table.
    pub(crate) fn markdown_row(&self) -> String {
        let log = self
            .log_bytes
            .map_or_else(|| "-".to_owned(), |bytes| format!("{bytes} bytes"));
        let mut notes = Vec::new();
        if self.truncated {
            notes.push("truncated".to_owned());
        }
        notes.extend(self.note.clone());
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

/// The status word `job list` and `job kill` print.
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
        crate::manager::JobStatus::Killed => match &record.reason {
            Some(reason) => {
                let reason = cell(reason, redact);
                if reason.is_empty() {
                    "killed".to_owned()
                } else {
                    format!("killed: {reason}")
                }
            }
            None => "killed".to_owned(),
        },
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

/// The session's processes and agents in the order of their ids, or `only` one kind.
pub(crate) async fn list_rows(
    host: &Host,
    only: Option<BackgroundKind>,
    redact: &(dyn Fn(&str) -> String + Send + Sync),
) -> Result<Vec<Row>> {
    let mut rows = Vec::new();
    if only != Some(BackgroundKind::Agent) {
        let jobs = manager::list(host).await?;
        let now = now_ms();
        rows.extend(jobs.iter().map(|job| Row::from_listed(job, now, redact)));
    }
    if only != Some(BackgroundKind::Command) {
        let now = now_ms();
        rows.extend(
            agents::list(host)
                .iter()
                .map(|(agent, state)| Row::from_agent(agent, *state, now, redact)),
        );
    }
    if only.is_none() {
        let now = now_ms();
        rows.extend(
            agents::runs(host)
                .iter()
                .map(|run| Row::from_run(run, now, redact)),
        );
    }
    // How waiting treats each one is the host's to say.
    let held = host
        .background()
        .map(|background| background.entries())
        .unwrap_or_default();
    for row in &mut rows {
        if let Some(entry) = held.iter().find(|entry| cell(&entry.id, redact) == row.id) {
            row.excluded = entry.excluded;
            row.wake_armed = entry.wake_armed;
        }
    }
    rows.sort_by(|left, right| natural_cmp(&left.id, &right.id));
    Ok(rows)
}

/// What to call the entries `only` leaves, when there are none.
pub(crate) fn noun(only: Option<BackgroundKind>) -> &'static str {
    match only {
        Some(BackgroundKind::Agent) => "agents",
        Some(BackgroundKind::Command) => "background commands",
        _ => "background jobs",
    }
}

pub(crate) fn safe_text(raw: &str, redact: &(dyn Fn(&str) -> String + Send + Sync)) -> String {
    cell(raw, redact)
}

fn name_cell(name: Option<&str>, redact: &(dyn Fn(&str) -> String + Send + Sync)) -> String {
    name.map(|name| cell(name, redact))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "-".to_owned())
}

/// Safe-render a metadata field to one line, then redact it. Metadata fields
/// that came from a user or the host must not carry terminal controls or break
/// the tab-separated or Markdown layout.
pub(crate) fn cell(raw: &str, redact: &dyn Fn(&str) -> String) -> String {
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
mod tests;
