//! `/permissions`: what decides a command before it runs, what a model reviewed, and what
//! the sandbox limits, on a page where the mode and the owner's rules can be changed.

mod check;
mod page;
mod reviewer;
mod rule;
mod screen;
mod words;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, CommandDoc, Error, FrontendServices, NoticeKind, PermissionMode,
    PermissionReport, Result, SessionHandle, SlashCommand, Warning,
};

pub(crate) use page::Part;
pub(crate) use screen::open;

use crate::text::{first_word, plain};

/// Every form the command takes, for whoever typed another.
const FORMS: &str = "use /permissions to see them, /permissions all, auto, or manual to set the mode, \
                      or /permissions forget <glob> or --all to take an answer back";

pub(super) struct Permissions;

#[async_trait]
impl SlashCommand for Permissions {
    fn name(&self) -> &str {
        "permissions"
    }

    fn usage(&self) -> &str {
        "[command]"
    }

    fn summary(&self) -> &str {
        "Look through and change what decides a command before it runs"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Opening permissions")
            .with_form("all", "Switching the permission mode")
            .with_form("auto", "Switching the permission mode")
            .with_form("manual", "Switching the permission mode")
            .with_form("forget", "Forgetting what you allowed")
    }

    fn opens(&self) -> bool {
        true
    }

    fn details(&self) -> &str {
        "Opens a page with the mode, your rules, what the reviewer decided, and what the sandbox limits.\n\n\
         - With no argument, `ls`, or `list`, it opens on the mode\n\
         - `Enter` changes the mode or a rule, and `a` adds a rule. A rule is saved in your own config\n\
         - `c` says what would happen to a command, without running it\n\
         - `Ctrl+S` on a mode makes it your default\n\
         - `r` on Auto chooses the model that reviews, and says who receives your commands with it\n\
         - `all`, `auto`, and `manual` set the mode for this session, and a resume keeps it\n\
         - `forget` drops one answer you gave for this session, spelled as it is listed, a local port grant, or all answers with `--all`; `rm`, `remove`, and `delete` do the same\n\
         - A change applies from the next command, so it works while a turn is running"
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("ls", "Look through what decides a command before it runs")
                .with_aliases(vec!["list".to_owned()])
                .with_details("With no argument, `/permissions` does the same."),
            CommandDoc::new("all", "Run every command no entry stops")
                .with_details("Sets the mode for this session, which a resume keeps."),
            CommandDoc::new("auto", "Have a model review a command no entry decides").with_details(
                "The reviewer is the model your config names in `model.permissions`, or your \
                 decision or default model. A command it flags is refused first, and you are \
                 asked when the agent tries again. Sets the mode for this session, which a \
                 resume keeps.",
            ),
            CommandDoc::new("manual", "Ask before a command no entry allows")
                .with_details("Sets the mode for this session, which a resume keeps."),
            CommandDoc::new("forget", "Take back what you allowed for this session")
                .with_usage("<glob> | <port> | --all")
                .with_aliases(["rm", "remove", "delete"].map(str::to_owned).to_vec())
                .with_details(
                    "Takes the glob or path as `/permissions` lists it, or a port and its local \
                     listen grant for this session and project. An entry in your config stays; \
                     remove that on the page.",
                ),
        ]
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let (verb, rest) = first_word(args);
        let done = match (verb, rest, PermissionMode::parse(verb)) {
            ("" | "ls" | "list", "", _) => return open(Part::Mode, services, session).await,
            (_, "", Some(mode)) => choose(&*session, mode).await,
            ("forget" | "rm" | "remove" | "delete", "--all", _) => forget(&*session, None).await,
            ("forget" | "rm" | "remove" | "delete", glob, _) if !glob.is_empty() => {
                forget(&*session, Some(glob)).await
            }
            _ => Err(Warning::new(
                format!("/permissions does not take {}", args.trim()),
                FORMS,
            )),
        };
        // Nothing changed when this warns, and the session goes on as it was.
        match done {
            Ok(said) => {
                services.done();
                services.notice(NoticeKind::Feedback, &said);
            }
            Err(warning) => services.warn(&warning),
        }
        Ok(())
    }
}

/// Set the mode, and name the project's when it asks for another.
async fn choose(
    session: &dyn SessionHandle,
    mode: PermissionMode,
) -> std::result::Result<String, Warning> {
    session
        .set_permission_mode(mode)
        .await
        .map_err(|error| refused("the permission mode could not be changed", &error))?;
    let what = match mode {
        PermissionMode::All => "a command runs unless an entry stops it",
        PermissionMode::Auto => "a model reviews a command no entry decides",
        _ => "a command no entry allows is asked about",
    };
    let mut said = format!(
        "Permission mode is now `{}` for this session: {what}",
        mode.as_str()
    );
    if let Ok(PermissionReport {
        project_mode: Some(project),
        ..
    }) = session.permissions().await
    {
        let _ = write!(
            said,
            "\n\nThe project asks for `{}` in {}",
            project.mode.as_str(),
            plain(&project.file)
        );
    }
    Ok(said)
}

/// Take back one answer or all of them.
async fn forget(
    session: &dyn SessionHandle,
    glob: Option<&str>,
) -> std::result::Result<String, Warning> {
    let gone = session
        .forget_permission(glob)
        .await
        .map_err(|error| refused("the answer could not be forgotten", &error))?;
    match (gone, glob) {
        (0, Some(glob)) => Err(Warning::new(
            format!("no answer in this session is spelled {glob}"),
            "/permissions lists the answers as they are spelled, and removes a rule in your config",
        )),
        (0, None) => Err(Warning::new(
            "there is nothing to forget: no answer was given for this session",
            "/permissions lists the rules in force, and removes one in your config",
        )),
        (1, _) => Ok("Forgot 1 answer; it is asked about again from the next command".to_owned()),
        (gone, _) => Ok(format!(
            "Forgot {gone} answers; they are asked about again from the next command"
        )),
    }
}

fn refused(what: &str, error: &Error) -> Warning {
    let hint = match error {
        Error::Reentrant(_) => {
            "start a child session to ask for another turn; a command cannot start one from inside the running session"
        }
        _ => "nothing changed; check that the session directory is writable, then try again",
    };
    Warning::new(format!("{what}: {error}"), hint)
}

#[cfg(test)]
mod tests;
