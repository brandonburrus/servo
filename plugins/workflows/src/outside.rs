//! What `servo workflow` says, where there is no session.

use std::path::Path;

use serde_json::{Value as Json, json};
use servo_agent_plugin_sdk::{Error, HostContext, Result, WorkflowSupport};

use crate::file::{Input, Kind, Step, Workflow};
use crate::flows::file_of;
use crate::folder::{Found, Listed, Shelves};
use crate::show;
use crate::start::{Workflows, limits, notes, outline, told};

const VERSION: u32 = 1;

/// A table from its headers and rows, laid out as the caller lays out its others.
pub type DrawTable = fn(Vec<String>, Vec<Vec<String>>) -> String;

/// What to say about the workflows that a session here could start.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Ask {
    /// All of them, and what was left out.
    List,
    /// The steps, inputs, and limits of the one with this name.
    Show(String),
    /// Everything that is wrong with the one that has this name or is in this folder.
    Check(String),
}

/// What was asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Answer {
    /// The text to print, with its last line ended.
    pub text: String,
    /// Whether a check found nothing. `true` for everything else.
    pub is_right: bool,
}

/// The name and description of every workflow that a session on `host` could start.
#[must_use]
pub fn workflows(host: &HostContext) -> Vec<(String, String)> {
    let found = Shelves::of(host).list().found.into_iter();
    let read = found.filter_map(|found| Some((found.name, found.read.ok()?.description)));
    read.collect()
}

/// Answer `ask` for a session on `host`, as JSON or as text with tables from `draw`.
///
/// # Errors
///
/// Says that there is no such workflow, or that the one to show cannot be read.
pub async fn answer(
    host: &HostContext,
    ask: &Ask,
    is_json: bool,
    draw: DrawTable,
) -> Result<Answer> {
    let shelves = Shelves::of(host);
    let held_back = shelves.held_back();
    let support = host.extension::<WorkflowSupport>().cloned();
    let workflows = Workflows::new(shelves, support);
    let mut is_right = true;
    let text = match ask {
        Ask::List => {
            let listed = workflows.list();
            match is_json {
                true => listing(&listed, held_back, host.project_trusted()).to_string(),
                false => table(&listed, held_back, draw),
            }
        }
        Ask::Show(name) => {
            let found = workflows.find(name, None)?;
            let workflow = match &found.read {
                Ok(workflow) => workflow,
                Err(problems) => return Err(Error::Invalid(told(name, problems))),
            };
            match is_json {
                true => shown(&found, workflow).to_string(),
                false => page(&found, workflow),
            }
        }
        Ask::Check(name) => {
            let found = match name.contains('/') || name == "." {
                true => {
                    Found::folder(Path::new(name), workflows.shelves()).map_err(Error::Invalid)?
                }
                false => workflows.find(name, None)?,
            };
            let problems = match &found.read {
                Ok(workflow) => workflows.problems(workflow, &found.at.path()).await,
                Err(problems) => problems.clone(),
            };
            is_right = problems.is_empty();
            match (is_json, is_right) {
                (true, _) => json!({
                    "schema_version": VERSION,
                    "name": found.name,
                    "path": found.at.path().to_string_lossy(),
                    "problems": problems.iter().map(|problem| json!({
                        "file": file_of(&found.name, problem),
                        "line": problem.line,
                        "step": problem.step,
                        "text": problem.text,
                    })).collect::<Vec<_>>(),
                })
                .to_string(),
                (false, true) => format!("{} is right.", found.name),
                (false, false) => told(&found.name, &problems),
            }
        }
    };
    // Names and texts of a file go to a terminal here.
    let text = text.trim_end().chars();
    let text = text.filter(|it| *it == '\n' || !it.is_control());
    Ok(Answer {
        text: text.chain(['\n']).collect(),
        is_right,
    })
}

fn table(listed: &Listed, held_back: usize, draw: DrawTable) -> String {
    let mut parts = Vec::new();
    let rows = listed.found.iter().filter_map(|found| {
        let inputs = show::inputs(found.read.as_ref().ok()?);
        let scope = found.scope.as_str().to_owned();
        let path = found.at.path().display().to_string();
        Some(vec![found.name.clone(), scope, inputs, path])
    });
    let rows: Vec<_> = rows.collect();
    parts.push(match rows.is_empty() {
        true => "no workflows found".to_owned(),
        false => {
            let headers = ["NAME", "SCOPE", "INPUTS", "PATH"].map(str::to_owned);
            draw(headers.to_vec(), rows).trim_end().to_owned()
        }
    });
    let shadowed = listed.shadowed.iter();
    let shadowed = shadowed.map(|found| format!("- {} {}", found.name, found.at.path().display()));
    let shadowed: Vec<_> = shadowed.collect();
    if !shadowed.is_empty() {
        let head = "shadowed (a project workflow has the name):";
        parts.push(format!("{head}\n{}", shadowed.join("\n")));
    }
    let broken = listed.found.iter().filter_map(|found| {
        let problems = found.read.as_ref().err()?;
        let more = match problems.len() {
            0 | 1 => String::new(),
            count => format!(", and {} more", count - 1),
        };
        let first = problems.first().map_or("", |first| &first.text);
        Some(format!(
            "- {}: {}{more}",
            found.name,
            show::brief(first, 200)
        ))
    });
    let broken: Vec<_> = broken.collect();
    if !broken.is_empty() {
        let head = "broken (servo workflow check <name> says everything):";
        parts.push(format!("{head}\n{}", broken.join("\n")));
    }
    if held_back > 0 {
        parts.push(format!(
            "not read: {held_back} workflow(s) of this project, which is not trusted; run servo \
             trust grant there"
        ));
    }
    parts.join("\n\n")
}

fn listing(listed: &Listed, held_back: usize, is_trusted: bool) -> Json {
    let entry = |found: &Found| {
        let mut entry = json!({
            "name": found.name,
            "scope": found.scope.as_str(),
            "path": found.at.path().to_string_lossy(),
        });
        match &found.read {
            Ok(workflow) => {
                entry["description"] = workflow.description.clone().into();
                entry["inputs"] = workflow.inputs.iter().map(input).collect();
            }
            Err(problems) => {
                let texts = problems.iter().map(|problem| Json::from(&*problem.text));
                entry["problems"] = texts.collect();
            }
        }
        entry
    };
    let (works, broken): (Vec<_>, Vec<_>) = listed.found.iter().partition(|it| it.read.is_ok());
    json!({
        "schema_version": VERSION,
        "project_trusted": is_trusted,
        "workflows": works.into_iter().map(entry).collect::<Vec<_>>(),
        "shadowed": listed.shadowed.iter().map(entry).collect::<Vec<_>>(),
        "broken": broken.into_iter().map(entry).collect::<Vec<_>>(),
        "held_back": held_back,
    })
}

fn input(input: &Input) -> Json {
    json!({
        "name": input.field.name,
        "type": input.field.ty.to_string(),
        "about": input.about,
        "optional": input.optional,
        "default": input.default.as_ref().map(crate::value::Value::json),
    })
}

fn page(found: &Found, workflow: &Workflow) -> String {
    let mut lines = vec![
        format!("{}: {}", workflow.name, workflow.description),
        found.at.path().display().to_string(),
    ];
    if !workflow.inputs.is_empty() {
        lines.extend([String::new(), "Inputs:".to_owned()]);
        let cells = workflow.inputs.iter().map(|input| {
            let default = input
                .default
                .as_ref()
                .map(|value| value.entries().join(", "));
            let needed = match (default, input.optional) {
                (Some(default), _) => format!("default: {default}"),
                (None, true) => "optional".to_owned(),
                (None, false) => "required".to_owned(),
            };
            let name = format!("  {}", input.field.name);
            [
                name,
                input.field.ty.to_string(),
                needed,
                input.about.clone(),
            ]
        });
        lines.push(show::aligned(&cells.collect::<Vec<_>>()));
    }
    lines.extend([String::new(), "Steps:".to_owned()]);
    outline(&workflow.steps, 1, &mut lines);
    lines.push(String::new());
    for (what, names) in [("Agents", &workflow.agents), ("Skills", &workflow.skills)] {
        if !names.is_empty() {
            lines.push(format!("{what}: {}", names.join(", ")));
        }
    }
    lines.push(format!("Limits: {}", limits(&workflow.limits)));
    lines.join("\n")
}

fn shown(found: &Found, workflow: &Workflow) -> Json {
    let spend = &workflow.limits.spend;
    // Exact enough for a limit that a person wrote.
    #[allow(clippy::cast_precision_loss)]
    let cost = spend.cost_micros.map(|cost| cost as f64 / 1e6);
    json!({
        "schema_version": VERSION,
        "name": workflow.name,
        "description": workflow.description,
        "scope": found.scope.as_str(),
        "path": found.at.path().to_string_lossy(),
        "inputs": workflow.inputs.iter().map(input).collect::<Vec<_>>(),
        "agents": workflow.agents,
        "skills": workflow.skills,
        "limits": {
            "cost_usd": cost,
            "tokens": spend.tokens,
            "requests": spend.requests,
            "time_s": workflow.limits.time.map(|time| time.as_secs()),
        },
        "steps": workflow.steps.iter().map(step).collect::<Vec<_>>(),
    })
}

fn step(it: &Step) -> Json {
    let mut entry = json!({
        "name": it.name,
        "line": it.line,
        "kind": match it.kind {
            Kind::Agent { .. } => "agent",
            Kind::Ask { .. } => "ask",
            Kind::Command { .. } => "command",
            Kind::Group { .. } => "group",
            Kind::Uses { .. } => "workflow",
        },
        "notes": notes(it),
    });
    if !it.steps().is_empty() {
        entry["steps"] = it.steps().iter().map(step).collect();
    }
    entry
}

#[cfg(test)]
mod tests;
