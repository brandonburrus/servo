//! The automations as text and as JSON, for `servo automation` and for the model.

use std::collections::BTreeMap;
use std::fmt;

use jiff::{Timestamp, ZonedDateTime};
use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::{QuestionLine, QuestionSection, Role, shown_path};

use crate::desk::Standing;
use crate::file::{Asking, Automation, GoesTo, Missed, Tell};
use crate::limits::{Limits, dollars};
use crate::log::{Line, Outcome};
use crate::manage::{Automations, Listed, last, next};
use crate::schedule::spelled;
use crate::state::Day;
use crate::words::{
    ON, Paint, clock, field, note, past, printed, sections, spelled_out, warning, when,
};

/// How many runs `show` has.
const LAST_RUNS: usize = 5;

/// How many entries of a log are listed unless more are asked for.
pub const LOGGED: usize = 20;

/// How automations are printed.
#[derive(Clone, Copy)]
pub enum Form<'a> {
    /// For a program.
    Json,
    /// To be read, in the colors of the [`Paint`], with tables from the [`DrawTable`].
    Text(Paint<'a>, DrawTable),
}

impl fmt::Debug for Form<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Json => "Json",
            Self::Text(..) => "Text",
        })
    }
}

/// What an automation did or is, in rows.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Table {
    pub headers: Vec<&'static str>,
    /// Each cell with its color.
    pub rows: Vec<Vec<(Role, String)>>,
    /// It stands below a heading: without its headers, and two spaces in.
    pub nested: bool,
}

/// Lays out a [`Table`], with a line break after each line.
pub type DrawTable = fn(Table) -> String;

/// The headers of what [`row`] gives.
const LOG: [&str; 5] = ["WHEN", "OUTCOME", "COST", "SESSION", "NOTE"];

impl Automations {
    /// All of them, one on each line, or as one JSON document.
    ///
    /// # Errors
    ///
    /// When what is kept of them cannot be read.
    pub async fn ls(&self, now: &ZonedDateTime, form: Form<'_>) -> Result<String, String> {
        let (all, day) = self.all(now).await?;
        let Form::Text(_, draw) = form else {
            let each: Vec<_> = all.iter().map(|listed| summary(listed, now)).collect();
            let mut today = spent(&day);
            today.insert("day_cost_usd".to_owned(), usd(self.desk.day_cost_micros));
            return Ok(document(&json!({ "automations": each, "today": today })));
        };
        if all.is_empty() {
            return Ok("no automations\n".to_owned());
        }
        let rows = all.iter().map(|listed| {
            let stands = match &listed.standing {
                _ if listed.trouble().is_some() => Role::Warn,
                Standing::On(_) => Role::User,
                Standing::Off(..) => Role::Dim,
                Standing::Changed(..) | Standing::Broken(_) => Role::Warn,
            };
            let ended = match listed.last().map(|line| line.outcome) {
                Some(Outcome::Failed | Outcome::Stopped) => Role::Alert,
                _ => Role::Dim,
            };
            vec![
                (Role::Accent, listed.name.clone()),
                (stands, state(listed).to_owned()),
                (Role::Prose, spelled_out(&next(listed, now))),
                (ended, last(listed, now).unwrap_or_else(|| "-".to_owned())),
                (Role::Prose, dollars(listed.entry.day.spent.cost_micros)),
            ]
        });
        Ok(draw(Table {
            headers: vec!["NAME", "STATE", "NEXT", "LAST RUN", "TODAY"],
            rows: rows.collect(),
            nested: false,
        }))
    }

    /// Everything about `name`, with its task whole.
    ///
    /// # Errors
    ///
    /// When there is no such automation, or what is kept of it cannot be read.
    pub async fn show(
        &self,
        name: &str,
        now: &ZonedDateTime,
        form: Form<'_>,
    ) -> Result<String, String> {
        let listed = self.one(name, now).await?;
        let Form::Text(paint, draw) = form else {
            let mut said = summary(&listed, now);
            if let Some(automation) = listed.standing.automation() {
                said.extend(settings(automation));
                let scripts = listed.scripts.iter();
                let scripts = scripts.map(|script| (script.file.clone(), json!(script.text)));
                said.insert("scripts".to_owned(), Value::Object(scripts.collect()));
            }
            let runs = listed.log.iter().take(LAST_RUNS).map(entry).collect();
            said.insert("last_runs".to_owned(), Value::Array(runs));
            return Ok(document(&Value::Object(said)));
        };
        let mut parts = vec![QuestionSection::new(name, self.standing_of(&listed, now))];
        if let Some(automation) = listed.standing.automation() {
            let outlook = self.desk.outlook(automation).await;
            if let Err(why) = &outlook {
                parts[0].lines.push(warning("Problem", why.clone()));
            }
            parts.extend(sections(
                automation,
                &listed.scripts,
                outlook.ok().as_ref(),
                self.desk.host.user_home().as_deref(),
                listed.entry.since.max(Timestamp::UNIX_EPOCH),
                now,
            ));
        }
        let mut runs: Vec<_> = listed.log.iter().take(LAST_RUNS).collect();
        runs.reverse();
        if runs.is_empty() {
            parts.push(QuestionSection::new("Last runs", vec![note("None yet")]));
            return Ok(printed(&parts, paint));
        }
        let mut text = printed(&parts, paint);
        text.push_str(&format!("\n{}\n", paint(Role::Heading, "Last runs")));
        text.push_str(&draw(Table {
            headers: LOG.to_vec(),
            rows: runs.iter().map(|line| row(line, now)).collect(),
            nested: true,
        }));
        Ok(text)
    }

    /// How it stands, in the first lines of what is shown of it.
    pub(crate) fn standing_of(&self, listed: &Listed, now: &ZonedDateTime) -> Vec<QuestionLine> {
        let mut lines = Vec::new();
        if let Some(automation) = listed.standing.automation() {
            lines.push(note(automation.description.clone()));
        }
        let stands = match &listed.standing {
            Standing::On(_) => field(ON.0, ON.1),
            Standing::Off(_, None) => field("State", "Off"),
            Standing::Off(_, Some(why)) => warning("State", format!("Off: {why}")),
            Standing::Changed(_, script) => {
                let what = script.as_deref().unwrap_or("the file");
                warning(
                    "State",
                    format!(
                        "Off, because {what} is not the one you approved. Turn it on to see what \
                         is different."
                    ),
                )
            }
            Standing::Broken(why) => warning("State", format!("Off, because {why}")),
        };
        lines.push(stands);
        for run in &listed.entry.runs {
            let session = run.session.as_ref().map(ToString::to_string);
            let session = session.unwrap_or_else(|| "starting".to_owned());
            let since = past(run.started, now);
            lines.push(match run.needs_you {
                true => warning("Waits for you", format!("{session}, since {since}")),
                false => field("At work", format!("{session}, since {since}")),
            });
        }
        if let Some(gave_up) = listed.gave_up() {
            lines.push(warning("Gave up", gave_up));
        }
        if listed.drafted {
            lines.push(field(
                "Change",
                "A change is saved, and is not on. Turn it on to see it.",
            ));
        }
        if let Some((at, last)) = &listed.checked {
            let said = format!("{}, {}", clock(*at, now), last.words());
            lines.push(match last.problem {
                Some(_) => warning("Last check", said),
                None => field("Last check", said),
            });
        }
        let day = &listed.entry.day;
        let runs = match day.runs {
            1 => "1 run".to_owned(),
            runs => format!("{runs} runs"),
        };
        let cost = dollars(day.spent.cost_micros);
        lines.push(field("Today", format!("{cost}, {runs}")));
        let file = self.desk.store.file(&listed.name);
        lines.push(field(
            "File",
            shown_path(&file, self.desk.host.user_home().as_deref()),
        ));
        lines
    }

    /// The last `limit` lines of the log of `name`, oldest first.
    ///
    /// # Errors
    ///
    /// When there is no such automation, or its log cannot be read.
    pub async fn log(
        &self,
        name: &str,
        limit: usize,
        now: &ZonedDateTime,
        form: Form<'_>,
    ) -> Result<String, String> {
        let listed = self.one(name, now).await?;
        let mut lines: Vec<_> = listed.log.iter().take(limit).collect();
        lines.reverse();
        let Form::Text(_, draw) = form else {
            // One on each line, because the log only grows.
            let lines = lines.into_iter().map(|line| format!("{}\n", entry(line)));
            return Ok(lines.collect());
        };
        if lines.is_empty() {
            return Ok(format!("{name} has not run yet\n"));
        }
        Ok(draw(Table {
            headers: LOG.to_vec(),
            rows: lines.into_iter().map(|line| row(line, now)).collect(),
            nested: false,
        }))
    }
}

/// The limits in one line.
pub(crate) fn spelled_limits(limits: &Limits) -> String {
    let tokens =
        |count: Option<u64>| count.map_or_else(String::new, |count| format!(" and {count} tokens"));
    format!(
        "{}{} a run, {}{} and {} runs a day, {}",
        dollars(limits.cost_micros),
        tokens(limits.tokens),
        dollars(limits.day_cost_micros),
        tokens(limits.day_tokens),
        limits.day_runs,
        spelled(limits.time)
    )
}

/// One word for how it stands.
pub(crate) fn state(listed: &Listed) -> &'static str {
    match &listed.standing {
        Standing::On(_) => "on",
        Standing::Off(..) => "off",
        Standing::Changed(..) => "changed",
        Standing::Broken(_) => "broken",
    }
}

fn row(line: &Line, now: &ZonedDateTime) -> Vec<(Role, String)> {
    let session = line.session.as_ref().map(ToString::to_string);
    let said = line.said();
    let ended = match line.outcome {
        Outcome::Completed => Role::User,
        Outcome::Skipped | Outcome::Ignored => Role::Dim,
        Outcome::Stopped | Outcome::Failed | Outcome::GaveUp => Role::Alert,
    };
    vec![
        (Role::Prose, past(line.at, now)),
        (ended, line.outcome.as_str().to_owned()),
        (Role::Prose, dollars(line.cost_micros)),
        (Role::Dim, session.unwrap_or_else(|| "-".to_owned())),
        (
            Role::Prose,
            said.map_or_else(String::new, |said| spelled_out(&said.replace('\n', " "))),
        ),
    ]
}

/// A [`Table`] in aligned columns, two spaces apart, without color and as wide as it gets.
pub fn plain_table(table: Table) -> String {
    let Table {
        headers,
        rows,
        nested,
    } = table;
    let headers = headers.into_iter().map(str::to_owned).collect::<Vec<_>>();
    let mut lines: Vec<Vec<String>> = rows
        .into_iter()
        .map(|row| row.into_iter().map(|(_, text)| text).collect())
        .collect();
    if !nested {
        lines.insert(0, headers);
    }
    let columns = lines.iter().map(Vec::len).max().unwrap_or(0);
    let wide: Vec<usize> = (0..columns)
        .map(|at| {
            let each = lines.iter().filter_map(|line| line.get(at));
            each.map(|cell| cell.chars().count()).max().unwrap_or(0)
        })
        .collect();
    let mut text = String::new();
    for line in lines {
        let cells = line.iter().zip(&wide);
        let line: String = cells
            .map(|(cell, &wide)| format!("{cell:wide$}  "))
            .collect();
        if nested {
            text.push_str("  ");
        }
        text.push_str(line.trim_end());
        text.push('\n');
    }
    text
}

pub(crate) fn document(value: &Value) -> String {
    let text = serde_json::to_string_pretty(value).unwrap_or_default();
    text + "\n"
}

#[allow(clippy::cast_precision_loss)] // No amount comes near 2^53 millionths.
fn usd(micros: u64) -> Value {
    Value::from(micros as f64 / 1_000_000.0)
}

fn spent(day: &Day) -> Map<String, Value> {
    let mut said = Map::new();
    said.insert("cost_usd".to_owned(), usd(day.spent.cost_micros));
    said.insert("tokens".to_owned(), day.spent.tokens.into());
    said.insert("runs".to_owned(), day.runs.into());
    said
}

/// What a list says of one.
fn summary(listed: &Listed, now: &ZonedDateTime) -> Map<String, Value> {
    let why = match &listed.standing {
        Standing::Off(_, why) => why.clone(),
        Standing::Broken(why) => Some(why.clone()),
        Standing::Changed(_, script) => {
            let what = script.as_deref().unwrap_or("its file");
            Some(format!("{what} is not the one that was approved"))
        }
        Standing::On(_) => None,
    };
    let next: Vec<_> = listed.next.iter().map(rfc3339).collect();
    let runs: Vec<_> = listed
        .entry
        .runs
        .iter()
        .map(|run| {
            json!({
                "session": run.session,
                "started": run.started,
                "needs_you": run.needs_you,
            })
        })
        .collect();
    let said = json!({
        "name": listed.name,
        "description": listed.standing.automation().map(|read| &read.description),
        "state": state(listed),
        "why": why,
        "change_saved": listed.drafted,
        "next": next,
        "check": listed.checked.as_ref().map(|(at, last)| {
            json!({
                "at": at,
                "next": listed.entry.check_at,
                "found": last.found,
                "new": last.new,
                "problem": last.problem,
            })
        }),
        "gave_up": listed.entry.given_up().map(|tries| json!({
            "branch": tries.fix.branch,
            "pull": tries.fix.pull,
            "checks": tries.fix.checks,
        })).collect::<Vec<_>>(),
        "running": runs,
        "last_run": listed.last().map(entry),
        "today": spent(&listed.entry.day.on(now.date())),
    });
    match said {
        Value::Object(said) => said,
        _ => Map::new(),
    }
}

/// The time with its offset, and without the name of its zone, which few readers know.
pub(crate) fn rfc3339(at: &ZonedDateTime) -> String {
    at.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

/// What the file of one says.
fn settings(automation: &Automation) -> Map<String, Value> {
    let limits = &automation.limits;
    let said = json!({
        "cwd": automation.cwd,
        "on": when(automation),
        "goes_to": match &automation.goes_to {
            GoesTo::New => "new",
            GoesTo::Continue | GoesTo::Session(_) => "continue",
            GoesTo::Dispatch => "dispatch",
        },
        "session": match &automation.goes_to {
            GoesTo::Session(session) => Some(session),
            _ => None,
        },
        "worktree": automation.worktree,
        "on_ask": match automation.on_ask {
            Asking::Wait => "wait".to_owned(),
            Asking::Refuse => "refuse".to_owned(),
            Asking::After(time) => spelled(time),
        },
        "model": automation.model,
        "effort": automation.effort.as_ref().map(ToString::to_string),
        "agent": automation.agent,
        "permissions": automation.permissions.map(|mode| mode.as_str()),
        "limits": {
            "cost_usd": usd(limits.cost_micros),
            "day_cost_usd": usd(limits.day_cost_micros),
            "tokens": limits.tokens,
            "day_tokens": limits.day_tokens,
            "day_runs": limits.day_runs,
            "time_s": limits.time.as_secs(),
        },
        "missed": match automation.missed {
            Missed::Once => "once",
            Missed::Skip => "skip",
        },
        "tell": match automation.tell {
            Tell::Always => "always",
            Tell::Problems => "problems",
            Tell::Never => "never",
        },
        "task": Some(&automation.task).filter(|_| automation.workflow.is_none()),
        "workflow": automation.workflow.as_ref().map(|flow| json!({
            "name": flow.name,
            "inputs": flow.inputs.iter().cloned().collect::<BTreeMap<_, _>>(),
        })),
    });
    match said {
        Value::Object(said) => said,
        _ => Map::new(),
    }
}

/// One line of a log.
fn entry(line: &Line) -> Value {
    json!({
        "at": line.at,
        "by": line.by,
        "item": line.item,
        "outcome": line.outcome.as_str(),
        "why": line.why,
        "answer": line.answer,
        "try": line.nth,
        "note": line.note,
        "session": line.session,
        "ended": line.ended,
        "cost_usd": usd(line.cost_micros),
        "tokens": line.tokens,
    })
}

#[cfg(test)]
mod tests;
