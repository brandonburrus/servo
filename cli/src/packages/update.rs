//! `servo plugin update`, and the look that a terminal has once a day.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;

use jiff::Timestamp;
use servo_agent_core::packages::{
    self, At, ByItself, Contents, Installed, Newer, Origin, PackagesConfig, Update,
};
use servo_agent_core::{BASH_ENV, ProjectConfigPolicy, grant_to_package, load_packages_config};

use super::{
    Context, MANY, agrees, asking, belonging, day, fail, grants, harness, hooks, installer_env,
    is_free, left_out, offered, origin_lines, place_lines, powers, refuse, runs_as_you, section,
    servers, skipped, unwritten, variables, wants_packages,
};
use crate::app::{self, Given};
use crate::args::{Fail, UpdatePackages};
use crate::table::printable;
use crate::update::daily::{is_due, lock, now, write};
use crate::worktree_cmd::Ask;

/// `servo plugin update [<name>]`.
pub(crate) fn run(asked: &UpdatePackages) -> Result<u8, Fail> {
    let context = Context::load()?;
    asking(|ask| update_in(&context, asked, ask, &mut crate::out::Out::stdout()))
}

/// What became of one package.
enum Done {
    Settled,
    Failed,
    /// It has an update, and there was nobody to ask.
    Unasked,
}

pub(super) fn update_in(
    context: &Context,
    asked: &UpdatePackages,
    mut ask: Option<Ask<'_>>,
    out: &mut dyn Write,
) -> Result<u8, Fail> {
    let mut installed = packages::installed(&context.home).map_err(|error| fail(&error))?;
    if let Some(name) = &asked.name {
        installed.retain(|package| package.name == *name);
        if installed.is_empty() {
            return Err(Fail::new(
                format!("no Agent Plugin called {} is installed", printable(name)),
                "list them with servo plugin ls",
            ));
        }
    }
    if installed.is_empty() {
        writeln!(out, "No Agent Plugin is installed").map_err(unwritten)?;
    }
    let (mut failed, mut unasked) = (false, false);
    for package in &installed {
        // Spelled out, because a mapped one would have to be borrowed for the whole loop.
        let ask: Option<Ask<'_>> = match &mut ask {
            Some(ask) => Some(&mut **ask),
            None => None,
        };
        match one(context, asked, package, ask, out)? {
            Done::Settled => {}
            Done::Failed => failed = true,
            Done::Unasked => unasked = true,
        }
    }
    if unasked {
        return Err(Fail::new(
            "there is no terminal to ask on, so nothing above was updated",
            "read the above, and pass --yes to update",
        ));
    }
    Ok(u8::from(failed))
}

fn one(
    context: &Context,
    asked: &UpdatePackages,
    installed: &Installed,
    mut ask: Option<Ask<'_>>,
    out: &mut dyn Write,
) -> Result<Done, Fail> {
    let name = &installed.name;
    let now = Timestamp::now();
    let refused = |error| refuse(&fail(&error)).map(|_| Done::Failed);
    let look = packages::look(&context.home, &context.config, installed, asked.latest, now);
    let said = match look {
        Err(error) => return refused(error),
        Ok(Update::Ready(newer)) => {
            return ready(context, asked, *newer, ask.take(), out);
        }
        Ok(Update::Current) => format!("{name} is up to date"),
        Ok(Update::Pinned) => format!(
            "{name} stays at {}, where you added it. Remove it and add it again to change that",
            held_to(installed)
        ),
        Ok(Update::TooYoung(from)) => format!(
            "{name} has a newer version, which it may have from {}. To take it now, pass --latest",
            day(from)
        ),
    };
    writeln!(out, "{said}").map_err(unwritten)?;
    Ok(Done::Settled)
}

pub(super) fn held_to(installed: &Installed) -> String {
    match &installed.origin {
        Origin::Repository {
            at: At::Tag(tag), ..
        } => format!("the tag {tag}"),
        _ => "its commit".to_owned(),
    }
}

fn ready(
    context: &Context,
    asked: &UpdatePackages,
    mut newer: Newer,
    mut ask: Option<Ask<'_>>,
    out: &mut dyn Write,
) -> Result<Done, Fail> {
    let name = newer.installed().name.clone();
    let refused = |error| refuse(&fail(&error)).map(|_| Done::Failed);
    if let Err(refusal) = is_free(newer.candidate().contents()) {
        return refuse(&refusal).map(|_| Done::Failed);
    }
    write!(out, "{}", describe(context, &newer)).map_err(unwritten)?;
    out.flush().map_err(unwritten)?;
    let restores = newer.restores();
    if !asked.yes {
        let Some(ask) = ask.as_deref_mut() else {
            return Ok(Done::Unasked);
        };
        let question = match restores {
            true => format!("Put the approved files of {name} back?"),
            false => format!("Update {name}?"),
        };
        if !agrees(ask, &question)? {
            writeln!(out, "{name} was not changed").map_err(unwritten)?;
            return Ok(Done::Settled);
        }
    }
    let mut ask = ask.filter(|_| !asked.yes);
    let mut granted = Vec::new();
    if let Some(ask) = ask.as_deref_mut() {
        let known = names_of_variables(newer.before());
        let mut offered = offered(context, newer.candidate());
        offered.retain(|variable| !known.contains(variable));
        granted = grants(ask, newer.candidate().contents(), offered)?;
    }
    let wants = newer.needs_packages()
        && wants_packages(newer.candidate().contents(), asked.install_packages, ask)?;
    if wants {
        writeln!(out, "Fetching the npm packages").map_err(unwritten)?;
        if let Err(error) = newer.install_dependencies(&installer_env(&context.sources.env)) {
            return refused(error);
        }
    }
    let installed = match newer.install() {
        Ok(installed) => installed,
        Err(error) => return refused(error),
    };
    let did = match restores {
        true => format!("The approved files of {name} are back"),
        false => format!("Updated {name}"),
    };
    writeln!(
        out,
        "{did}. New sessions have it, and a running one after /reload"
    )
    .map_err(unwritten)?;
    for variable in granted {
        if let Err(error) = grant_to_package(&context.sources, &name, &variable) {
            app::fail_from(error).print();
            return Ok(Done::Failed);
        }
    }
    if installed.dependencies_installed == Some(false) {
        writeln!(
            out,
            "Its npm packages were not fetched, so its programs may not work"
        )
        .map_err(unwritten)?;
    }
    Ok(Done::Settled)
}

fn names_of_variables(contents: Option<&Contents>) -> BTreeSet<String> {
    let contents = contents.into_iter();
    contents
        .flat_map(|contents| contents.variables.keys().cloned())
        .collect()
}

/// What differs from the installed version, with what runs outside the sandbox first.
fn describe(context: &Context, newer: &Newer) -> String {
    let (installed, candidate) = (newer.installed(), newer.candidate());
    let (before, after) = (newer.before(), candidate.contents());
    let version = |version: &Option<String>| version.as_deref().map(printable);
    let mut text = installed.name.clone();
    match (version(&installed.version), version(&after.version)) {
        (Some(old), Some(new)) if old != new => {
            let _ = write!(text, " {old} to {new}");
        }
        (_, Some(new)) => {
            let _ = write!(text, " {new}");
        }
        _ => {}
    }
    text.push_str("\n\n");
    for (label, value) in origin_lines(candidate.origin(), candidate.date()) {
        let _ = writeln!(text, "{label:<8} {}", printable(&value));
    }
    if newer.restores() {
        text.push_str("\nIts files are not the ones you approved. These are, with what differs:\n");
    }
    let old_place = place_lines(&installed.origin);
    if old_place != place_lines(candidate.origin()) {
        let lines: Vec<String> = old_place
            .iter()
            .map(|(label, value)| format!("{label:<8} {value}"))
            .collect();
        section(&mut text, "It came from another place before:", &lines);
    }
    let runs = |contents: &Contents| {
        let own = harness(contents).into_iter();
        let own = own.map(|it| vec![format!("a plugin for Servo itself: {}", it.line)]);
        let others = [servers(contents), hooks(contents)].concat();
        own.chain(others).collect::<Vec<_>>()
    };
    let can = |contents: &Contents| {
        let can = harness(contents).map(|it| powers(&it)).unwrap_or_default();
        can.into_iter().map(|it| vec![it]).collect::<Vec<_>>()
    };
    let has = |contents: &Contents| {
        let programs = contents.programs.iter().map(|it| format!("program {it}"));
        let skills = contents
            .skills
            .iter()
            .map(|it| format!("skill {}", it.name));
        let agents = contents
            .agents
            .iter()
            .map(|it| format!("agent {}", it.name));
        let commands = contents.commands.iter();
        let commands = commands.map(|it| format!("command /{}", it.name));
        let own = harness(contents).unwrap_or_default();
        let named = |kind: &str, names: Vec<String>| {
            let lines = names.into_iter().map(|name| vec![format!("{kind}{name}")]);
            lines.collect::<Vec<_>>()
        };
        let mut lines = named("command for the model ", own.tools);
        lines.extend(named("slash command /", own.commands));
        lines.extend(named("canvas ", own.canvases));
        lines.extend(named("provider of models ", own.providers));
        lines.extend(named("sandbox ", own.sandboxes));
        lines.extend(own.prompt.map(|prompt| {
            let text = prompt.trim().lines().map(str::to_owned).collect();
            belonging(
                "text that the model reads in every session:".to_owned(),
                text,
            )
        }));
        let all = programs.chain(skills).chain(agents).chain(commands);
        lines.extend(all.map(|line| vec![line]));
        lines
    };
    let old = |of: &dyn Fn(&Contents) -> Vec<Vec<String>>| before.map(of).unwrap_or_default();
    // The files say it all when there is nothing to compare with.
    if before.is_some() {
        section(
            &mut text,
            "Runs outside the sandbox, + from now on and - no longer:",
            &differences(&old(&runs), &runs(after)),
        );
        if after.harness.is_some() && before.is_some_and(|it| it.harness.is_none()) {
            text.push_str(&runs_as_you());
        }
        section(
            &mut text,
            "What it can do in your sessions, + from now on and - no longer:",
            &differences(&old(&can), &can(after)),
        );
        section(
            &mut text,
            "What it has, + new and - gone:",
            &differences(&old(&has), &has(after)),
        );
    }
    let known = names_of_variables(before);
    let mut asks = after.clone();
    asks.variables.retain(|name, _| !known.contains(name));
    section(
        &mut text,
        match after.harness {
            Some(_) => "Variables that it names now:",
            None => "Variables that its servers name now:",
        },
        &variables(context, &asks),
    );
    let files = newer.files();
    for (what, paths) in [
        ("Changed", &files.changed),
        ("New", &files.added),
        ("Removed", &files.removed),
    ] {
        let mut shown: Vec<String> = paths.iter().take(MANY).cloned().collect();
        if paths.len() > MANY {
            shown.push(format!("and {} more", paths.len() - MANY));
        }
        let heading = format!("{what} files ({}):", paths.len());
        section(&mut text, &heading, &shown);
    }
    if newer.needs_packages()
        && let Some(needed) = &after.dependencies
    {
        let heading = format!(
            "npm packages it needs, at the versions in {}. Fetching them is a question of its \
             own:",
            needed.lockfile
        );
        section(&mut text, &heading, &needed.direct);
    }
    let was_left_out = before.map(skipped).unwrap_or_default();
    let mut new = left_out(candidate);
    new.retain(|line| !was_left_out.contains(line));
    section(&mut text, "Not loaded:", &new);
    text.push('\n');
    text
}

/// The entries of `new` that `old` has not, after a `+`, and those of `old` that are gone.
fn differences(old: &[Vec<String>], new: &[Vec<String>]) -> Vec<String> {
    let only = |sign: char, these: &[Vec<String>], others: &[Vec<String>]| {
        let entries = these.iter().filter(|entry| !others.contains(entry));
        let lines = entries.flat_map(|entry| {
            entry.iter().enumerate().map(|(index, line)| match index {
                0 => format!("{sign} {line}"),
                _ => format!("  {line}"),
            })
        });
        lines.collect::<Vec<_>>()
    };
    [only('+', new, old), only('-', old, new)].concat()
}

/// Update the packages that may do so by themselves, when a day went by since the last time,
/// and answer the line that says what came of it.
pub(crate) fn by_itself(home: &Path, given: &Given) -> Option<String> {
    // The keys are the owner's alone, so they are read as from a folder with no project.
    let policy = ProjectConfigPolicy::IgnoreUntrusted;
    let sources = app::sources_at(Some(Path::new("/")), policy, given).ok()?;
    if sources.env.contains_key(BASH_ENV) {
        return None;
    }
    let config = load_packages_config(&sources).ok()?;
    by_itself_in(home, &config, now())
}

pub(super) fn by_itself_in(home: &Path, config: &PackagesConfig, now: u64) -> Option<String> {
    let installed = packages::installed(home).ok()?;
    if !(installed.iter()).any(|package| config.updates_by_itself(&package.name)) {
        return None;
    }
    // Another terminal that looks right now says what it finds.
    let _lock = lock(home, "packages-update.lock")?;
    let file = home.join("cache").join("agent-plugins.json");
    let tried = std::fs::read(&file).ok();
    let tried = tried.and_then(|text| serde_json::from_slice(&text).ok());
    if !is_due(tried, now) {
        return None;
    }
    // Written first, so that a network that is down is also asked once a day.
    write(&file, now.to_string().as_bytes()).ok()?;
    let at = Timestamp::from_second(i64::try_from(now).ok()?).ok()?;
    news(&packages::update_by_itself(home, config, at))
}

fn news(done: &[ByItself]) -> Option<String> {
    let (mut updated, mut waiting) = (Vec::new(), Vec::new());
    for done in done {
        match done {
            ByItself::Updated(name) => updated.push(name.as_str()),
            ByItself::Waits(name) => waiting.push(name.as_str()),
        }
    }
    let mut said = Vec::new();
    if !updated.is_empty() {
        said.push(format!(
            "Updated {}, which new sessions have",
            updated.join(", ")
        ));
    }
    match waiting[..] {
        [] => {}
        [name] => said.push(format!(
            "An update of {name} waits for your yes. See it with servo plugin update {name}"
        )),
        _ => said.push(format!(
            "Updates of {} wait for your yes. See them with servo plugin update",
            waiting.join(", ")
        )),
    }
    (!said.is_empty()).then(|| said.join(". "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_says_what_came_of_the_daily_look() {
        let updated = |name: &str| ByItself::Updated(name.to_owned());
        let waits = |name: &str| ByItself::Waits(name.to_owned());
        assert_eq!(news(&[]), None);
        assert_eq!(
            news(&[updated("a"), waits("b"), updated("c")]).unwrap(),
            "Updated a, c, which new sessions have. An update of b waits for your yes. See it \
             with servo plugin update b"
        );
        assert_eq!(
            news(&[waits("a"), waits("b")]).unwrap(),
            "Updates of a, b wait for your yes. See them with servo plugin update"
        );
    }
}
