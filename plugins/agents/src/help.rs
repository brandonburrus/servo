//! What `/help` says of the agents a person set up: one entry for each definition.

use std::path::Path;

use servo_agent_plugin_sdk::{
    FoundProgram, HelpEntry, HelpSection, ProgramPlace, SpendLimits, TakesHandoff,
};

use crate::definition::Definition;
use crate::render::{program_description, usd};
use crate::start::Agents;

/// The most of the instructions that is shown, in bytes. A file can be a megabyte, and
/// this goes with the list of commands to every surface of the session.
const TEXT_MAX: usize = 16 * 1024;

const ABOUT: &str = "Agents that you set up once, each with its own instructions and limits. Start \
     one by name, or ask the model to use it.";
const EMPTY: &str = "You have none yet. An agent is a Markdown file in `~/.servo/agents/`, or in \
     `.servo/agents/` for one project.";

/// What the programs stand under, wherever agents are listed.
const EXTERNAL: &str = "External Agents";

/// The section, or `None` where no agent can be started.
pub(crate) fn section(agents: &Agents) -> Option<HelpSection> {
    if agents.settings.max_depth == 0 {
        return None;
    }
    let definitions = agents.catalog.definitions.iter();
    let entries = definitions.map(|definition| entry(agents, definition));
    let entries = entries.chain(agents.programs.iter().map(program));
    Some(
        HelpSection::new("Agents", ABOUT)
            .with_empty(EMPTY)
            .with_entries(entries.collect()),
    )
}

fn entry(agents: &Agents, definition: &Definition) -> HelpEntry {
    let name = &definition.name;
    let mut model = match definition.model.as_deref() {
        // A short name nobody has set is shown as the file has it.
        Some(model) => agents.placed(model).unwrap_or(model).to_owned(),
        None => "the same as your session".to_owned(),
    };
    if let Some(effort) = &definition.effort {
        model.push_str(&format!(", with {effort} effort"));
    }
    let access = match (definition.read_only, definition.worktree) {
        (true, _) => "reads the project and cannot change it",
        (_, true) => "works in a worktree of its own",
        _ => "the same as your session",
    };
    let commands = match &definition.commands {
        None => "all".to_owned(),
        Some(globs) if globs.is_empty() => "none".to_owned(),
        Some(globs) => globs.join(", "),
    };
    let mut entry = HelpEntry::new(name, &definition.description)
        .with_fact("Model", model)
        .with_fact("Access", access)
        .with_fact("Commands", commands);
    if let Some(limits) = spelled(&definition.limits) {
        entry = entry.with_fact("Limit", limits);
    }
    if !definition.skills.is_empty() {
        entry = entry.with_fact("Skills", definition.skills.join(", "));
    }
    entry
        .with_fact("File", place(agents, &definition.path))
        .with_text(cut(definition.instructions.as_deref().unwrap_or_default()))
        .with_insert(format!("/agents start --agent {name} "))
        .with_handoff(takes(agents, definition))
}

/// What the "Hand off to" list says of it.
fn takes(agents: &Agents, definition: &Definition) -> TakesHandoff {
    let about = match (definition.read_only, definition.worktree) {
        (true, _) => "Read only",
        (_, true) => "In a worktree of its own",
        _ => "",
    };
    let model = definition.model.as_deref();
    let effort = definition.effort.as_ref();
    TakesHandoff::new(about)
        .with_model(model.map(|model| agents.placed(model).unwrap_or(model).to_owned()))
        .with_effort(effort.map(ToString::to_string))
}

/// What the "Hand off to" list says of a program.
fn takes_as(program: &FoundProgram) -> TakesHandoff {
    let runs = match program.allowed {
        Some(ProgramPlace::Worktree) => "It runs by its own settings, in a worktree of its own.",
        Some(_) => "It runs by its own settings, in your folder.",
        None => "It runs by its own settings. You are asked before its first use in a project.",
    };
    TakesHandoff::new(format!("Your own {}, on its plan", program.name.title()))
        .with_runs(Some(runs.to_owned()))
}

fn program(program: &FoundProgram) -> HelpEntry {
    let name = program.name.as_str();
    let place = match program.allowed {
        Some(ProgramPlace::Worktree) => "works in a worktree of its own",
        Some(_) => "works in your folder",
        None => "you are asked before its first use in a project",
    };
    HelpEntry::new(name, program_description(program.name))
        .with_fact("Access", place)
        .with_fact(
            "Commands",
            "its own settings decide, and Servo's sandbox does not cover it",
        )
        .with_insert(format!("/agents start --agent {name} "))
        .with_handoff(takes_as(program))
        .with_group(EXTERNAL)
}

/// The limits in words: `40 requests, $2.50`.
fn spelled(limits: &SpendLimits) -> Option<String> {
    let counted = |count: Option<u64>, one: &str| {
        count.map(|count| match count {
            1 => format!("1 {one}"),
            count => format!("{count} {one}s"),
        })
    };
    let parts: Vec<String> = [
        counted(limits.requests, "request"),
        counted(limits.tokens, "token"),
        limits.cost_micros.map(|micros| match micros % 10_000 {
            0 => format!("${:.2}", usd(micros)),
            _ => format!("${}", usd(micros)),
        }),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// Where the file is, from the project or from the home when it is in one.
fn place(agents: &Agents, path: &Path) -> String {
    let dirs = &agents.settings.dirs;
    let within = |dir: Option<&Path>| dir.and_then(|dir| path.strip_prefix(dir).ok());
    if let Some(inside) = within(dirs.project_root.as_deref()) {
        return inside.display().to_string();
    }
    servo_agent_plugin_sdk::shown_path(path, dirs.home.as_deref())
}

fn cut(text: &str) -> String {
    if text.len() <= TEXT_MAX {
        return text.to_owned();
    }
    let kept = &text[..text.floor_char_boundary(TEXT_MAX)];
    let kept = kept.rsplit_once('\n').map_or(kept, |(kept, _)| kept);
    format!("{kept}\n\nThe rest is in the file.")
}

#[cfg(test)]
mod tests;
