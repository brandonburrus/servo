//! How an agent is listed: a line for the model, a table row for a person, and an
//! object for a script.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{
    AgentInfo, AgentProgram, FoundProgram, ProgramInfo, display_safe, format_usd, read_only_mark,
};

use crate::definition::Definition;

/// What the host scrubs from text before anyone reads it.
pub(crate) type Redact<'a> = &'a (dyn Fn(&str) -> String + Send + Sync);

/// The header and divider of the `/agents` table.
pub(crate) const TABLE_HEADER: &str = "| ID | Agent | State | Requests | Cost | Time | Notes |\n\
                                       |---|---|---|---|---|---|---|";

/// The header and divider of the table of definitions.
pub(crate) const DEFINITIONS_HEADER: &str = "| Name | Model | Description | Commands |\n\
                                             |---|---|---|---|";

/// The most letters of a description the table shows. Files written for a model to
/// choose from go on for a paragraph, which would leave a table of one row a screen.
const DESCRIPTION_MAX: usize = 120;

/// One line for `agent list`, with its fields separated by tabs.
pub(crate) fn line(info: &AgentInfo, now_ms: u64, redact: Redact<'_>) -> String {
    let mut fields = cells(info, now_ms, redact).to_vec();
    if info.program.is_none() {
        fields[3].push_str(if info.requests == 1 {
            " request"
        } else {
            " requests"
        });
    }
    fields.extend(notes(info, redact));
    fields.join("\t")
}

/// One row of the `/agents` table.
pub(crate) fn table_row(info: &AgentInfo, now_ms: u64, redact: Redact<'_>) -> String {
    let notes = notes(info, redact).join("; ");
    let cells = cells(info, now_ms, redact);
    let cells: Vec<String> = cells
        .iter()
        .chain([&notes])
        .map(|cell| cell.replace('|', "\\|"))
        .collect();
    format!("| {} |", cells.join(" | "))
}

/// One row of the table of definitions. `model` is the one the agent is started with,
/// or `None` for that of the session.
pub(crate) fn definition_row(
    definition: &Definition,
    model: Option<&str>,
    redact: Redact<'_>,
) -> String {
    let commands = match &definition.commands {
        None => "all".to_owned(),
        Some(globs) if globs.is_empty() => "none".to_owned(),
        Some(globs) => globs.join(", "),
    };
    let cells = [
        &definition.name,
        model.unwrap_or("inherit"),
        &sentence(&one_line(&definition.description, redact)),
        &commands,
    ]
    .map(|cell| one_line(cell, redact).replace('|', "\\|"));
    format!("| {} |", cells.join(" | "))
}

/// One row of the table of definitions, for another program.
pub(crate) fn program_row(program: &FoundProgram) -> String {
    let (name, description) = (program.name.as_str(), program_description(program.name));
    format!("| {name} | its own | {description} | its own |")
}

/// What a program is, for a person.
pub(crate) fn program_description(program: AgentProgram) -> String {
    format!(
        "Your own {}, with its own sign-in and plan",
        program.title()
    )
}

/// What `info` was started from, by the name that starts another.
pub(crate) fn definition(info: &AgentInfo) -> Option<&str> {
    let program = info.program.as_ref();
    program
        .map(|it| it.program.name.as_str())
        .or(info.definition.as_deref())
}

/// The first sentence of `text`, cut at a word when it goes on for too long.
fn sentence(text: &str) -> String {
    let first = match text.find(". ") {
        Some(end) => &text[..=end],
        None => text,
    };
    if first.chars().count() <= DESCRIPTION_MAX {
        return first.to_owned();
    }
    let kept: String = first.chars().take(DESCRIPTION_MAX).collect();
    let kept = kept.rsplit_once(' ').map_or(&*kept, |(kept, _)| kept);
    format!("{}...", kept.trim_end_matches([',', ';', ':', '(']))
}

/// One object of `agent list --json`.
pub(crate) fn object(info: &AgentInfo, redact: Redact<'_>) -> Value {
    let text = |text: &Option<String>| text.as_deref().map(redact);
    json!({
        "id": info.id,
        "label": redact(&info.label),
        "state": info.state.as_str(),
        "reason": text(&info.reason),
        "task": redact(&info.task),
        "definition": info.definition,
        "program": info.program.as_ref().map(program),
        "session_id": info.session_id,
        "depth": info.depth,
        "model": info.model,
        "effort": info.effort,
        "requests": info.requests,
        "tokens": info.tokens,
        "cost_usd": info.cost_micros.map(usd),
        "limits": {
            "requests": info.limits.requests,
            "tokens": info.limits.tokens,
            "cost_usd": info.limits.cost_micros.map(usd),
        },
        "started_at_ms": info.started_at_ms,
        "ended_at_ms": info.ended_at_ms,
        "activity": text(&info.activity),
        "read_only": info.read_only,
        "enforced": info.enforced,
        "branch": info.branch,
    })
}

fn program(info: &ProgramInfo) -> Value {
    json!({
        "name": info.program.name.as_str(),
        "version": info.program.version,
        "on_plan": info.program.on_plan,
        "session_id": info.session,
        "input_tokens": info.input_tokens,
        "output_tokens": info.output_tokens,
    })
}

/// The id, label, state, requests, cost, and time an agent has taken.
fn cells(info: &AgentInfo, now_ms: u64, redact: Redact<'_>) -> [String; 6] {
    let until = info.ended_at_ms.unwrap_or(now_ms);
    [
        info.id.clone(),
        one_line(&info.label, redact),
        info.state.to_string(),
        match info.program {
            Some(_) => "-".to_owned(),
            None => info.requests.to_string(),
        },
        match (&info.program, info.cost_micros) {
            (Some(program), _) => program.program.paid_by().to_owned(),
            (None, Some(micros)) => format_usd(usd(micros)),
            (None, None) => "-".to_owned(),
        },
        elapsed(until.saturating_sub(info.started_at_ms) / 1000),
    ]
}

/// What sets an agent apart, and what it is doing or why it ended.
fn notes(info: &AgentInfo, redact: Redact<'_>) -> Vec<String> {
    let read_only = read_only_mark(info.read_only, info.enforced).map(str::to_owned);
    let now = if info.state.is_live() {
        &info.activity
    } else {
        &info.reason
    };
    let text = |text: &Option<String>| text.as_deref().map(|text| one_line(text, redact));
    let program = info.program.as_ref();
    let version = program.map(|it| format!("{} {}", it.program.name.title(), it.program.version));
    let tokens = program
        .filter(|it| it.input_tokens > 0 || it.output_tokens > 0)
        .map(|it| {
            let (input, output) = (it.input_tokens, it.output_tokens);
            format!("{input} tokens in, {output} out")
        });
    // Only one that has ended can go on elsewhere.
    let opens = program
        .filter(|_| !info.state.is_live())
        .and_then(|it| Some(format!("open it with {}", it.opens_with()?)));
    [
        version,
        read_only,
        text(&info.branch),
        text(now),
        tokens,
        opens,
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Text that cannot break a line of a list, or act on the terminal that shows it.
pub(crate) fn one_line(text: &str, redact: Redact<'_>) -> String {
    redact(&display_safe(text))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn usd(micros: u64) -> f64 {
    micros as f64 / 1e6
}

/// A length of time in its largest whole unit: `12s`, `3m`, `4h`, `2d`.
fn elapsed(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3_600 => format!("{}m", seconds / 60),
        3_600..86_400 => format!("{}h", seconds / 3_600),
        _ => format!("{}d", seconds / 86_400),
    }
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| u64::try_from(since.as_millis()).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
