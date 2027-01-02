//! Agent Plugins on the page of `/plugin`: their rows, and what is said of each, whether it
//! is installed or not.

use servo_agent_plugin_sdk::packages::{
    PackageAbout, PackageGrant, PackageHarness, PackageListing, PackagePart, PackageSkipped,
    PackageState, PackageVariable,
};
use servo_agent_plugin_sdk::{BrowserCell, BrowserRow, PageAction, PageKey, PagePart, Role};

use super::page::{SETTINGS, TURN, WIDE};
use crate::text::{cell, listed, many, padded, plain};

mod flow;
mod settings;
mod update;

pub(super) use flow::Flow;

/// What starts the id of a row of one, which can have the name of a plugin's setting.
pub(super) const ROW: &str = "package:";

pub(super) const ADD: &str = "add";
pub(super) const UPDATE: &str = "update";
pub(super) const REMOVE: &str = "remove";

/// The most of a description of a part that is shown, in characters.
const LONG: usize = 160;

pub(super) fn row(package: &PackageListing) -> BrowserRow {
    let about = &package.about;
    let mark = match package.state {
        PackageState::Changed => BrowserCell::new("▲", Role::Warn),
        PackageState::Off => BrowserCell::new("–", Role::Faint),
        _ => BrowserCell::new("✓", Role::User),
    };
    let does = plain(about.description.as_deref().unwrap_or_default());
    let update = match has_update(package) {
        true => BrowserCell::new("update", Role::Accent),
        false => BrowserCell::default(),
    };
    BrowserRow::new(
        format!("{}{does}", padded(&about.name, WIDE)),
        mark,
        vec![0],
    )
    .with_id(format!("{ROW}{}", about.name))
    .with_name(Some(about.name.clone()))
    .with_title(Some(about.name.clone()))
    .with_at(version(about))
    .with_cells(vec![update])
    .with_quiet(package.state == PackageState::Off)
    .with_actions(actions(package))
}

fn has_update(package: &PackageListing) -> bool {
    package.update.is_some() && package.state != PackageState::Changed
}

fn actions(package: &PackageListing) -> Vec<PageAction> {
    let turn = match package.state {
        PackageState::Changed => "Put its files back",
        PackageState::Off => "Turn on",
        _ => "Turn off",
    };
    let update = match has_update(package) {
        true => "Update",
        false => "Look for an update",
    };
    let update = PageAction::new(UPDATE, Some(PageKey::Letter('u')), update);
    let mut actions = vec![PageAction::new(TURN, Some(PageKey::Enter), turn)];
    actions.extend((package.state != PackageState::Changed).then_some(update));
    actions.push(PageAction::new(
        SETTINGS,
        Some(PageKey::Letter('s')),
        "Settings",
    ));
    actions.push(PageAction::new(
        REMOVE,
        Some(PageKey::Letter('x')),
        "Remove",
    ));
    actions
}

/// Its version and who made it, as far as they are known.
pub(super) fn version(about: &PackageAbout) -> String {
    let version = about.version.as_deref().map(plain);
    let author = about.author.as_deref().map(plain);
    let author = author.map(|author| format!("by {author}"));
    let said: Vec<String> = version.into_iter().chain(author).collect();
    said.join(" ")
}

/// A line that asks for something, after the sign that a changed row has too.
fn warning(text: impl std::fmt::Display) -> PagePart {
    PagePart::Field {
        name: "▲".to_owned(),
        value: text.to_string(),
        tone: Role::Warn,
    }
}

/// What the page says of an installed one.
pub(super) fn details(package: &PackageListing) -> Vec<PagePart> {
    let about = &package.about;
    let mut parts = Vec::new();
    if let Some(description) = &about.description {
        parts.extend([PagePart::text(plain(description)), PagePart::text("")]);
    }
    let mut warnings = Vec::new();
    let on = match package.state {
        PackageState::Changed => {
            let text = "Its files are not the ones you agreed to, so it is off.";
            warnings.push(warning(text));
            false
        }
        PackageState::PartlyApproved(count) => {
            warnings.push(warning(format_args!(
                "{} of it you were never shown, and off. Remove it and add it again to see \
                 what is new.",
                many(count, "part")
            )));
            true
        }
        state => state == PackageState::On,
    };
    if on && !package.missing.is_empty() {
        let missing = listed(&package.missing);
        warnings.push(warning(format_args!(
            "{} {missing}. Press s to give it.",
            match about.harness {
                Some(_) => "It needs",
                None => "A server of it needs",
            }
        )));
    }
    if on && !about.npm.is_empty() {
        warnings.push(warning(
            "Its npm packages were not fetched, so its programs may not work. Remove it and \
             add it again to fetch them.",
        ));
    }
    if !warnings.is_empty() {
        parts.append(&mut warnings);
        parts.push(PagePart::text(""));
    }
    parts.push(PagePart::field("State", if on { "on" } else { "off" }));
    parts.push(PagePart::field("From", about.from.clone()));
    if !about.at.is_empty() {
        parts.push(PagePart::Field {
            name: String::new(),
            value: about.at.clone(),
            tone: Role::Dim,
        });
    }
    if let Some(update) = package.update.as_ref().filter(|_| has_update(package)) {
        let version = update.version.as_deref().map(plain);
        let version = version.unwrap_or_else(|| "a newer version".to_owned());
        let waits = match update.waits {
            true => ", waits for your yes",
            false => "",
        };
        parts.push(PagePart::Field {
            name: "Update".to_owned(),
            value: format!("{version}, first seen {}{waits}", update.since),
            tone: Role::Accent,
        });
    }
    let typed = |part: &PackagePart| format!("/{}", part.name);
    let typed = [&about.commands, &about.skills]
        .into_iter()
        .flatten()
        .map(typed);
    let harness = about.harness.iter();
    let own = harness.clone().flat_map(|it| &it.commands);
    let typed: Vec<String> = own.map(|name| format!("/{name}")).chain(typed).collect();
    if !typed.is_empty() {
        parts.push(PagePart::field("For you", typed.join("\n")));
    }
    let canvases: Vec<String> = harness.clone().flat_map(|it| it.canvases.clone()).collect();
    if !canvases.is_empty() {
        parts.push(PagePart::field("Canvases", canvases.join("\n")));
    }
    let providers: Vec<String> = harness
        .clone()
        .flat_map(|it| it.providers.clone())
        .collect();
    if !providers.is_empty() {
        parts.push(PagePart::field("Providers of models", providers.join("\n")));
    }
    let sandboxes: Vec<String> = harness
        .clone()
        .flat_map(|it| it.sandboxes.clone())
        .collect();
    if !sandboxes.is_empty() {
        parts.push(PagePart::field("Sandboxes", sandboxes.join("\n")));
    }
    let tools = harness.flat_map(|it| &it.tools);
    let mut model: Vec<String> = tools.map(|name| format!("the {name} command")).collect();
    for (parts, one) in [(&about.skills, "skill"), (&about.agents, "agent")] {
        model.extend((!parts.is_empty()).then(|| many(parts.len(), one)));
    }
    let commands = about.runs.iter().filter_map(|run| run.command.as_ref());
    model.extend(commands.map(|command| format!("the {command} command")));
    model.extend(about.programs.iter().map(|it| format!("the {it} program")));
    if !model.is_empty() {
        parts.push(PagePart::field("For the model", model.join("\n")));
    }
    if about.harness.is_some() || !about.runs.is_empty() {
        parts.push(heading("Runs outside the sandbox", Role::Alert));
        parts.extend(runs(about));
    }
    parts.extend(about.harness.iter().flat_map(powers));
    parts
}

/// What a plugin for Servo itself can do in sessions.
fn powers(harness: &PackageHarness) -> Vec<PagePart> {
    if harness.can.is_empty() {
        return Vec::new();
    }
    let can = harness.can.iter().map(|it| PagePart::text(it.as_str()));
    let head = heading("What it can do in your sessions", Role::Warn);
    std::iter::once(head).chain(can).collect()
}

/// What there is to know of a program that no sandbox holds.
fn runs_as_you() -> PagePart {
    warning(
        "It runs as you, with your files and your network. Servo can't hold it back, so add it \
         only if you trust who made it.",
    )
}

fn heading(text: &str, tone: Role) -> PagePart {
    PagePart::Heading {
        text: text.to_owned(),
        note: None,
        tone,
        counts: None,
    }
}

/// Each thing it runs, with what there is to know of it.
fn runs(about: &PackageAbout) -> impl Iterator<Item = PagePart> + '_ {
    let harness = about.harness.iter().flat_map(|harness| {
        [
            PagePart::Command {
                text: harness.line.clone(),
            },
            PagePart::note("A plugin for Servo itself, beside each session."),
        ]
    });
    let runs = about.runs.iter().flat_map(|run| {
        let command = run.command.iter();
        let calls = command.map(|command| format!("The model calls it as {command}."));
        let notes = run.notes.iter().cloned().chain(calls);
        std::iter::once(PagePart::Command {
            text: run.line.clone(),
        })
        .chain(notes.map(PagePart::note))
    });
    harness.chain(runs)
}

/// The parts of one kind under their name, each with what it says it does.
fn told(name: &str, before: &str, these: &[PackagePart]) -> Vec<PagePart> {
    if these.is_empty() {
        return Vec::new();
    }
    let told = these.iter().map(|part| {
        let does = plain(part.description.as_deref().unwrap_or_default());
        let cut = match does.char_indices().nth(LONG) {
            Some((at, _)) => format!("{}…", does[..at].trim_end()),
            None => does,
        };
        PagePart::Field {
            name: format!("{before}{}", part.name),
            value: cut,
            tone: Role::Dim,
        }
    });
    let head = [PagePart::text(""), PagePart::text(name)];
    head.into_iter().chain(told).collect()
}

/// What is in one that is not installed, with what runs outside the sandbox first.
pub(super) fn inside(about: &PackageAbout) -> Vec<PagePart> {
    let mut parts = Vec::new();
    if about.runs.is_empty() && about.harness.is_none() {
        parts.push(heading("Runs nothing outside the sandbox", Role::Dim));
    } else {
        parts.push(heading("Runs outside the sandbox", Role::Alert));
        parts.extend(runs(about));
    }
    if let Some(harness) = &about.harness {
        parts.push(runs_as_you());
        parts.extend(powers(harness));
    }
    let own = about.harness.clone().unwrap_or_default();
    let bare = |names: &[String]| -> Vec<PackagePart> {
        let names = names.iter();
        names.map(|name| PackagePart::new(name, None)).collect()
    };
    let prompt = own.prompt.as_deref().map(|prompt| {
        [
            PagePart::text(""),
            PagePart::text("A text that the model reads in every session"),
            PagePart::note(plain(prompt.trim())),
        ]
    });
    let programs = bare(&about.programs);
    let have = [
        told("Commands for the model", "", &bare(&own.tools)),
        told("Slash commands", "/", &bare(&own.commands)),
        told("Canvases", "", &bare(&own.canvases)),
        told("Providers of models", "", &bare(&own.providers)),
        told("Sandboxes", "", &bare(&own.sandboxes)),
        told("Commands", "/", &about.commands),
        told("Skills", "/", &about.skills),
        told("Agents", "", &about.agents),
        told("Programs, in the sandbox", "", &programs),
        prompt.into_iter().flatten().collect(),
    ]
    .concat();
    if !have.is_empty() {
        parts.push(heading("What you get", Role::User));
        // The first kind needs no line before it.
        parts.extend(have.into_iter().skip(1));
    }
    if !about.variables.is_empty() || !about.npm.is_empty() {
        parts.push(heading("Asks for", Role::Warn));
        for (at, variable) in about.variables.iter().enumerate() {
            let name = if at == 0 { "Variables" } else { "" };
            let line = format!("{}, {}", variable.name, given(variable));
            parts.push(PagePart::field(name, line));
        }
        if !about.npm.is_empty() {
            parts.push(PagePart::field("npm packages", about.npm.join(", ")));
        }
    }
    parts
}

/// What becomes of a variable that a package names.
fn given(variable: &PackageVariable) -> String {
    match &variable.given {
        Some(given) => source(given),
        None if variable.in_environment => "set in your environment".to_owned(),
        None if variable.has_default => "not set, and there is a default".to_owned(),
        None => "not set in your environment".to_owned(),
    }
}

/// Where a variable's value comes from.
pub(super) fn source(given: &PackageGrant) -> String {
    match given {
        PackageGrant::Environment(name) => format!("from {name} of your environment"),
        PackageGrant::Secret(name) => format!("the secret {name}"),
        _ => "set in your config".to_owned(),
    }
}

/// What the owner reads before they install it.
pub(super) fn proposed(about: &PackageAbout) -> Vec<PagePart> {
    let mut parts = named(about);
    let mut whence = vec![about.from.as_str(), about.at.as_str()];
    whence.retain(|part| !part.is_empty());
    parts.push(PagePart::note(whence.join(", ")));
    parts.extend(inside(about));
    if about.variables.iter().any(asked) || !about.npm.is_empty() {
        parts.push(PagePart::text(""));
        parts.push(PagePart::note(
            "Servo asks about each of these after you choose Install.",
        ));
    }
    parts.extend(left_out(&about.skipped));
    parts
}

/// Whether there is something to ask about a variable: the environment has it, and nobody
/// said yet where its value comes from.
pub(super) fn asked(variable: &PackageVariable) -> bool {
    variable.in_environment && variable.given.is_none()
}

/// Its name, its version, who made it, and what it says of itself.
pub(super) fn named(about: &PackageAbout) -> Vec<PagePart> {
    let head = PagePart::heading_with(about.name.clone(), version(about), Role::Prose);
    let description = about.description.as_deref().map(plain);
    let description = description.map(PagePart::text);
    std::iter::once(head).chain(description).collect()
}

pub(super) fn left_out(skipped: &[PackageSkipped]) -> Vec<PagePart> {
    if skipped.is_empty() {
        return Vec::new();
    }
    let these = skipped.iter().map(|part| PagePart::Field {
        name: String::new(),
        value: format!("{}: {}", part.what, part.why),
        tone: Role::Dim,
    });
    let head = heading("Not loaded", Role::Dim);
    std::iter::once(head).chain(these).collect()
}

/// Whether it says `text`, which is in lower case.
pub(super) fn says(about: &PackageAbout, text: &str) -> bool {
    let parts = [&about.commands, &about.skills, &about.agents];
    let parts = parts.into_iter().flatten().map(|part| &part.name);
    let runs = about.runs.iter().filter_map(|run| run.command.as_ref());
    let own = about.harness.iter();
    let own = own
        .flat_map(|it| {
            [
                &it.tools,
                &it.commands,
                &it.canvases,
                &it.providers,
                &it.sandboxes,
            ]
        })
        .flatten();
    [&about.name]
        .into_iter()
        .chain(&about.description)
        .chain(&about.author)
        .chain(parts)
        .chain(runs)
        .chain(&about.programs)
        .chain(own)
        .any(|said| said.to_lowercase().contains(text))
}

/// The installed ones as `/plugin ls` prints them, before the plugins.
pub(super) fn markdown(packages: &[PackageListing]) -> String {
    if packages.is_empty() {
        return String::new();
    }
    let rows = packages.iter().map(|package| {
        let state = match package.state {
            PackageState::Off => "disabled".to_owned(),
            PackageState::Changed => "off, its files changed".to_owned(),
            PackageState::PartlyApproved(count) => {
                format!("enabled, but for {}", many(count, "part"))
            }
            PackageState::On => "enabled".to_owned(),
            _ => String::new(),
        };
        let about = &package.about;
        let version = plain(about.version.as_deref().unwrap_or_default());
        let from = cell(&plain(&about.from));
        format!(
            "| `{}` {} | {state} | {from} |\n",
            about.name,
            cell(&version)
        )
    });
    format!(
        "| Agent Plugin | State | From |\n| - | - | - |\n{}\n",
        rows.collect::<String>()
    )
}

#[cfg(test)]
mod tests;
