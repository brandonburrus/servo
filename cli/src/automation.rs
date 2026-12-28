//! `servo automation`: list and change the owner's automations, and the service that starts
//! them.

use std::io::{self, IsTerminal as _};
use std::sync::Arc;

use jiff::ZonedDateTime;
use servo_agent_core::{ConfigOverride, plugin_config};
use servo_agent_plugin_automations::{self as automations, Automations};

use crate::app::{self, Given};
use crate::args::{AutomationArgs, Fail};
use crate::config::{editor, exit, open_editor};
use crate::out::Out;
use crate::sessions;
use crate::verbs::{self, Verb};
use crate::worktree_cmd::{Ask, on_terminal};

pub(crate) mod host;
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
    let now = ZonedDateTime::now();
    let mut on_terminal = on_terminal;
    let ask: Option<Ask<'_>> = match io::stdin().is_terminal() {
        true => Some(&mut on_terminal),
        false => None,
    };
    let mut out = Out::stdout();
    let runtime = crate::driving_runtime()?;
    match args {
        AutomationArgs::Ls { json } => {
            out.text(runtime.block_on(all.ls(&now, json)).map_err(refused)?)?;
        }
        AutomationArgs::Show { name, json } => {
            let shown = runtime.block_on(all.show(&name, &now, json));
            out.text(shown.map_err(refused)?)?;
        }
        AutomationArgs::Log { name, limit, json } => {
            let limit = limit.unwrap_or(automations::LOGGED);
            let log = runtime.block_on(all.log(&name, limit, &now, json));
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
                true => format!("{name} is off."),
                false => format!("{name} was off already."),
            })?;
        }
        AutomationArgs::Run { name } => {
            let session = runtime.block_on(all.run(&name, &now)).map_err(refused)?;
            out.line(session.as_str())?;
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
        .map_err(|error| Fail::read(error.message(), "correct the config file"))
}

/// What the automations are called, for whoever completes a name.
pub(crate) fn names() -> Result<Vec<String>, String> {
    let all = Automations::new(Arc::new(host::Runs), 0);
    all.map_err(|error| error.to_string())?.names()
}

/// Whether any of them is on, whatever the config says.
pub(crate) fn any_on() -> Result<bool, String> {
    let all = Automations::new(Arc::new(host::Runs), 0);
    all.map_err(|error| error.to_string())?.any_on()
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
    let Some(editor) = editor(&std::env::vars().collect()) else {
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
    out.text(proposal.plain())?;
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
    out.line(format!("{name} is on. It runs next on {next}."))?;
    Ok(0)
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
