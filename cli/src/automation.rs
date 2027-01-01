//! `servo automation`: list and change the owner's automations, and the service that starts
//! them.

use std::io::{self, IsTerminal as _};
use std::path::PathBuf;
use std::sync::Arc;

use jiff::{Timestamp, ZonedDateTime};
use servo_agent_core::{ConfigOverride, plugin_config};
use servo_agent_plugin_automations::{self as automations, Automations, Form, NotStarted};
use servo_agent_plugin_sdk::{BrowserCell, Role};

use crate::app::{self, Given};
use crate::args::{Access, AutomationArgs, Fail};
use crate::config::{editor, exit, open_editor};
use crate::out::Out;
use crate::table::{Cell, Gives, column, render, render_below};
use crate::verbs::{self, Verb};
use crate::worktree_cmd::{Ask, on_terminal};
use crate::{sessions, style};

mod commits;
pub(crate) mod host;
#[cfg(any(test, not(target_os = "linux")))]
mod links;
pub(crate) mod runner;
pub(crate) mod script;
pub(crate) mod service;

/// What to do about an automation that cannot be used as it is.
const HINT: &str = "servo automation ls says how each of them stands";

pub(crate) fn run(
    args: AutomationArgs,
    verb: &Verb,
    overrides: &[ConfigOverride],
) -> Result<u8, Fail> {
    if args == AutomationArgs::Serve {
        return service::serve(verb, overrides);
    }
    let all = load(verb, overrides)?;
    if let Some(file) = closed_to_model(&all) {
        return Err(Fail::new(
            format!(
                "the sandbox keeps {} closed to commands, so servo automation cannot say how the \
                 automations stand",
                file.display()
            ),
            "run automation ls or automation show <name>, without servo in front; Servo answers \
             those outside the sandbox",
        ));
    }
    let now = ZonedDateTime::now();
    let mut on_terminal = on_terminal;
    let ask: Option<Ask<'_>> = match io::stdin().is_terminal() {
        true => Some(&mut on_terminal),
        false => None,
    };
    let mut out = Out::stdout();
    let runtime = crate::driving_runtime()?;
    let form = |json| match json {
        true => Form::Json,
        false => Form::Text(&paint, draw),
    };
    match args {
        AutomationArgs::Ls { json } => {
            out.text(
                runtime
                    .block_on(all.ls(&now, form(json)))
                    .map_err(refused)?,
            )?;
        }
        AutomationArgs::Show { name, json } => {
            let shown = runtime.block_on(all.show(&name, &now, form(json)));
            out.text(shown.map_err(refused)?)?;
        }
        AutomationArgs::Test { name, json } => {
            return runtime.block_on(test(&all, &name, ask, &mut out, form(json)));
        }
        AutomationArgs::Log { name, limit, json } => {
            let limit = limit.unwrap_or(automations::LOGGED);
            let log = runtime.block_on(all.log(&name, limit, &now, form(json)));
            out.text(log.map_err(refused)?)?;
        }
        AutomationArgs::Add { name } => {
            add(&all, &name)?;
            return runtime.block_on(enable(&all, &name, ask, &mut out));
        }
        AutomationArgs::Enable { name } => {
            return runtime.block_on(enable(&all, &name, ask, &mut out));
        }
        AutomationArgs::Disable { name } => {
            let was_on = runtime.block_on(all.turn_off(&name)).map_err(refused)?;
            out.line(match was_on {
                true => style::stdout(format!("`{name}` is off.")),
                false => format!("{name} was off already."),
            })?;
        }
        AutomationArgs::Run { name } => {
            return runtime.block_on(start(&all, &name, ask, &mut out));
        }
        AutomationArgs::Rm { name, yes } => return rm(&all, &name, yes, ask, &mut out),
        AutomationArgs::Serve => {}
    }
    Ok(0)
}

/// The owner's automations, while the plugin is on.
fn load(verb: &Verb, overrides: &[ConfigOverride]) -> Result<Automations, Fail> {
    let needs = verb.needs;
    let (sources, setup, plugins) = app::load_at(
        None,
        needs.policy()?,
        needs.plugin_set()?,
        &Given::from(overrides),
    )?;
    app::require_plugin(&plugins, verbs::AUTOMATIONS)?;
    let host = app::host_context(&sources);
    let config = plugin_config(&setup.plugins, automations::PLUGIN_ID, &host);
    automations::automations(&config, Arc::new(host::Runs))
        .map_err(|error| Fail::of(&error, "correct the config file"))
}

/// What the automations are called, for whoever completes a name.
pub(crate) fn names() -> Result<Vec<String>, String> {
    let all = Automations::new(Arc::new(host::Runs), 0);
    all.map_err(|error| error.to_string())?.names()
}

/// Whether any of them is on, whatever the config says. `None` in a command of the model that
/// may not know.
pub(crate) fn any_on() -> Result<Option<bool>, String> {
    let all = Automations::new(Arc::new(host::Runs), 0);
    let all = all.map_err(|error| error.to_string())?;
    match closed_to_model(&all) {
        Some(_) => Ok(None),
        None => all.any_on().map(Some),
    }
}

/// The file that says how `all` stand, when this is a command of the model and the file is
/// closed to it. For a person the same is a problem with the file.
fn closed_to_model(all: &Automations) -> Option<PathBuf> {
    match Access::from_env() {
        Access::AgentBash => all.closed(),
        Access::Human => None,
    }
}

/// What ran since Servo was last started, for the terminal that starts now. What cannot be
/// read is told by whatever is about the automations, and keeps nobody from starting.
pub(crate) fn news() -> Vec<BrowserCell> {
    let all = Automations::new(Arc::new(host::Runs), 0);
    all.ok()
        .and_then(|all| all.news(Timestamp::now()).ok())
        .unwrap_or_default()
}

/// `text` in the color of `role`, on a terminal that has any.
fn paint(role: Role, text: &str) -> String {
    painted(&style::stdout_ink(), role, text)
}

fn painted(ink: &style::Ink, role: Role, text: &str) -> String {
    match role {
        // Bold as well, as it is on the page that the terminal shows.
        Role::Heading => match ink.paint(Role::Accent, text) {
            painted if painted == text => painted,
            painted => format!("\x1b[1m{painted}"),
        },
        Role::Prose => text.to_owned(),
        _ => ink.paint(role, text),
    }
}

/// A table of automations, as wide as the terminal at most.
fn draw(table: automations::Table) -> String {
    let columns = table.headers.into_iter().map(|header| {
        let gives = match header {
            "SESSION" => Gives::Id,
            "NEXT" | "LAST RUN" | "NOTE" => Gives::End,
            _ => Gives::Nothing,
        };
        column(header, gives)
    });
    let cell = |(role, text)| match role {
        Role::Prose => Cell::from(text),
        _ => Cell::from((role, text)),
    };
    let rows = table.rows.into_iter();
    let rows = rows.map(|row| row.into_iter().map(cell).collect::<Vec<_>>());
    match table.nested {
        true => render_below(columns.collect(), rows.collect(), 2),
        false => render(columns.collect(), rows.collect()),
    }
}

fn refused(why: String) -> Fail {
    Fail::new(why, HINT)
}

/// Have the owner write the new automation `name` in their editor.
fn add(all: &Automations, name: &str) -> Result<(), Fail> {
    if all
        .names()
        .map_err(refused)?
        .iter()
        .any(|known| known == name)
    {
        return Err(Fail::new(
            format!("there is an automation {name} already"),
            format!("servo automation show {name} shows it; its file can be changed in any editor"),
        ));
    }
    let file = all.file(name).map_err(refused)?;
    let Some(editor) = editor(&crate::app::process_env()) else {
        return Err(Fail::new(
            "no editor is configured",
            format!(
                "set $VISUAL or $EDITOR, or write {} yourself and run servo automation enable {name}",
                file.display()
            ),
        ));
    };
    let failed = |error: io::Error| {
        Fail::new(
            format!("a draft could not be written: {error}"),
            "check that there is space in the folder for temporary files",
        )
    };
    let (_, cwd) = sessions::store()?;
    let template = Automations::template(&cwd);
    // An editor knows by the ending how to show it.
    let draft = tempfile::Builder::new()
        .prefix(&format!("{name}-"))
        .suffix(".md")
        .tempfile()
        .map_err(failed)?;
    std::fs::write(draft.path(), &template).map_err(failed)?;
    let status = open_editor(&editor, draft.path()).map_err(|error| {
        Fail::new(
            format!("the editor {editor} could not be started: {error}"),
            "check $VISUAL or $EDITOR",
        )
    })?;
    let text = std::fs::read_to_string(draft.path()).map_err(failed)?;
    if !status.success() {
        return Err(Fail::new(
            format!(
                "the editor exited with {}, so nothing was saved",
                exit(status)
            ),
            "save and quit the editor normally to keep what you wrote",
        ));
    }
    if text == template || text.trim().is_empty() {
        return Err(Fail::new(
            "nothing was changed, so there is no new automation",
            "say in the file when it runs and what it does, and save it",
        ));
    }
    all.create(name, &text).map_err(refused)
}

/// Show the owner all of `name`, and turn it on when they say so.
async fn enable(
    all: &Automations,
    name: &str,
    ask: Option<Ask<'_>>,
    out: &mut Out,
) -> Result<u8, Fail> {
    let now = ZonedDateTime::now();
    let proposal = all.saved(name, &now).await.map_err(|why| {
        let file = all.file(name).ok().filter(|file| file.exists());
        let fix = file.map(|file| format!("change {} and try again", file.display()));
        Fail::new(why, fix.unwrap_or_else(|| HINT.to_owned()))
    })?;
    out.text(proposal.text(&paint))?;
    let Some(ask) = ask else {
        return Err(Fail::new(
            format!("{name} was not turned on, because nobody can be asked here"),
            "run it in a terminal, or use /automation",
        ));
    };
    if !yes(ask, &format!("\nTurn {name} on? [y/N] "))? {
        out.line(format!("{name} was not turned on."))?;
        return Ok(1);
    }
    let next = all.turn_on(&proposal, &now).await.map_err(refused)?;
    out.line(style::stdout(format!("`{name}` is on. {next}.")))?;
    Ok(0)
}

/// Start a run of `name`. Whoever is there is asked whether to go past a limit of the day.
async fn start(
    all: &Automations,
    name: &str,
    ask: Option<Ask<'_>>,
    out: &mut Out,
) -> Result<u8, Fail> {
    let mut started = all.run(name, false, &ZonedDateTime::now()).await;
    if let (Err(NotStarted::Full(why)), Some(ask)) = (&started, ask) {
        style::say(style::stderr(why));
        if !yes(ask, &format!("Run {name} anyway? [y/N] "))? {
            style::say(style::stderr(format!("{name} was not started.")));
            return Ok(1);
        }
        started = all.run(name, true, &ZonedDateTime::now()).await;
    }
    let session = started.map_err(|kept| match kept {
        NotStarted::Full(why) => Fail::new(why, "run it in a terminal to go past the limit"),
        NotStarted::Kept(why) => refused(why),
        _ => refused("the run did not start".to_owned()),
    })?;
    out.line(session.as_str())?;
    Ok(0)
}

/// Look once for what would start `name`. A script that the owner has not approved is shown to
/// them first.
async fn test(
    all: &Automations,
    name: &str,
    ask: Option<Ask<'_>>,
    out: &mut Out,
    form: Form<'_>,
) -> Result<u8, Fail> {
    let now = ZonedDateTime::now();
    let unseen = all.unseen(name, &now).await.map_err(refused)?;
    if let Some(proposal) = &unseen {
        // What is found is all that a program is to read.
        let ink = style::stderr_ink();
        style::say(proposal.text(&|role, text| painted(&ink, role, text)));
        let Some(ask) = ask else {
            return Err(Fail::new(
                format!("the script of {name} did not run, because you have not approved it"),
                "run it in a terminal, or turn the automation on",
            ));
        };
        if !yes(ask, "Run the script once? [y/N] ")? {
            style::say(style::stderr("It did not run."));
            return Ok(1);
        }
    }
    let trial = all.test(name, unseen.as_ref(), &now, form).await;
    let trial = trial.map_err(refused)?;
    out.text(&trial.text)?;
    if trial.problems.is_empty() {
        return Ok(0);
    }
    Err(Fail::new(
        trial.problems.join("\n"),
        match trial.needs_login {
            true => "run gh auth login. An automation that is on tries again every hour",
            false => "an automation turns off after 5 failures in a row; this one does not count",
        },
    )
    .exiting(1))
}

fn rm(
    all: &Automations,
    name: &str,
    sure: bool,
    ask: Option<Ask<'_>>,
    out: &mut Out,
) -> Result<u8, Fail> {
    if !all
        .names()
        .map_err(refused)?
        .iter()
        .any(|known| known == name)
    {
        return Err(refused(format!("there is no automation {name}")));
    }
    if !sure {
        let Some(ask) = ask else {
            return Err(Fail::new(
                format!("{name} was not deleted, because nobody can be asked here"),
                "pass --yes to delete it without a question",
            ));
        };
        if !yes(ask, &format!("Delete {name}? Its sessions stay. [y/N] "))? {
            out.line(format!("{name} was not deleted."))?;
            return Ok(1);
        }
    }
    let runtime = crate::driving_runtime()?;
    runtime.block_on(all.remove(name)).map_err(refused)?;
    out.line(format!("{name} is deleted."))?;
    Ok(0)
}

fn yes(ask: Ask<'_>, question: &str) -> Result<bool, Fail> {
    let answer = ask(question).map_err(|error| {
        let problem = format!("the answer could not be read: {error}");
        Fail::new(problem, "run it again in a terminal")
    })?;
    let answer = answer.trim();
    Ok(answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes"))
}

#[cfg(test)]
mod tests;
