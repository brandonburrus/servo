//! The model's `widget` command: how to write one, trying it, and asking the owner.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    Asked, Command, CommandEffect, CommandIo, CommandSpec, Error, Invocation, NoticeKind,
    QuestionReply, QuestionRequest, Result, SESSION_TMP_DIR, SESSIONS_DIR, SessionOps,
};
use tokio::io::{AsyncWrite, AsyncWriteExt as _};

use crate::ID;
use crate::ask::{Asker, Decision, Wants};
use crate::check::{Place, attempt};
use crate::folder::Folder;
use crate::hub::{Hub, apart};
use crate::manifest::check_name;
use crate::words::{ADD, CHECK, GUIDE, HELP, SUMMARY, USAGE};

pub(crate) struct WidgetCommand(pub(crate) Arc<Hub>);

/// What it printed, and how it ended.
struct Said {
    text: String,
    code: i32,
}

impl WidgetCommand {
    async fn answer(&self, invocation: &Invocation, io: &mut CommandIo) -> Result<Said> {
        let words: Vec<&str> = invocation.argv.iter().map(String::as_str).collect();
        let done = |text: String| Ok(Said { text, code: 0 });
        match words[..] {
            ["guide"] => done(GUIDE.to_owned()),
            ["check", folder] if !folder.starts_with('-') => self.check(folder, invocation).await,
            ["add", folder] if !folder.starts_with('-') => {
                done(self.add(folder, invocation, io).await?)
            }
            [] => Err(Error::Invalid(format!("expected a subcommand\n{USAGE}"))),
            [name @ ("guide" | "check" | "add"), ..] => Err(Error::Invalid(format!(
                "the arguments of {name} could not be read\n{USAGE}"
            ))),
            [other, ..] => Err(Error::Invalid(format!(
                "{other} is not something that you can do here\n{USAGE}"
            ))),
        }
    }

    async fn check(&self, folder: &str, invocation: &Invocation) -> Result<Said> {
        let session = attended(invocation).map_err(Error::Invalid)?;
        let (name, files) = self.read(folder, invocation, session).await?;
        let tried = attempt(&self.0, &name, &files, Place::of(session)).await;
        let tried = tried.map_err(Error::Other)?;
        Ok(Said {
            code: i32::from(!tried.problems.is_empty()),
            text: tried.text(&files.manifest),
        })
    }

    async fn add(
        &self,
        folder: &str,
        invocation: &Invocation,
        io: &mut CommandIo,
    ) -> Result<String> {
        let session = attended(invocation).map_err(Error::Invalid)?;
        // Read once. What is tried, shown, saved, and run are these bytes.
        let (name, files) = self.read(folder, invocation, session).await?;
        let store = self.0.store().map_err(Error::Other)?;
        store.has_room(&name).map_err(Error::Other)?;
        let tried = attempt(&self.0, &name, &files, Place::of(session)).await;
        let tried = tried.map_err(Error::Other)?;
        if tried.broke {
            return Err(Error::Other(format!(
                "it does not get through a recorded session, so the user was not asked:\n{}",
                tried.text(&files.manifest).trim_end()
            )));
        }
        let before = store.before(&name);
        if let Some((kept, before)) = &before
            && kept.on
            && before.digest() == files.digest()
        {
            return Ok(format!("{name} is on already, with the same files.\n"));
        }
        let wants = Wants {
            name: &name,
            files: &files,
            place: before
                .as_ref()
                .map(|(kept, _)| kept.place)
                .or(files.manifest.line)
                .unwrap_or(servo_agent_plugin_sdk::WidgetPlace::AboveField),
            before: before.as_ref().map(|(_, before)| before),
            preview: tried.preview(),
            is_wished: true,
        };
        // The limit on the call is for a command that hangs, and not for a person who reads.
        let paused = invocation.pause_timeout();
        let decided = wants.decide(&mut InCall(io)).await?;
        drop(paused);
        let Decision::On { without_messages } = decided else {
            let shown = invocation.cwd.join(folder);
            tell(
                session,
                &format!(
                    "{name} was not turned on. Its files are in {} until this session ends",
                    shown.display()
                ),
            );
            return Err(Error::Other(format!(
                "the user said no, so {name} was not turned on; ask what should be different"
            )));
        };
        let saved = {
            let (name, files) = (name.clone(), files.clone());
            apart(move || store.turn_on(&name, &files, without_messages)).await
        };
        saved.map_err(Error::Other)?;
        self.0.look_again();
        tell(session, &format!("{name} is on. /widgets turns it off"));
        let without = match without_messages {
            true => ", without their messages and what commands print",
            false => "",
        };
        Ok(format!("The user turned {name} on{without}.\n"))
    }

    /// The name and the files of the widget in `folder`. What the model's own commands may
    /// not read is refused, because this reads it for them.
    async fn read(
        &self,
        folder: &str,
        invocation: &Invocation,
        session: &dyn SessionOps,
    ) -> Result<(String, Folder)> {
        let path = invocation.cwd.join(folder);
        let home = self.0.host.servo_home()?;
        // The session's own temporary files are among those of all sessions, which are closed.
        let id = session.id().to_string();
        let own = home.join(SESSIONS_DIR).join(id).join(SESSION_TMP_DIR);
        let denied = session.read_denied();
        let cwd = session.cwd();
        let read = apart(move || {
            let shown = path.display();
            let cannot = |error: std::io::Error| format!("{shown} could not be read: {error}");
            let real = fs::canonicalize(&path).map_err(cannot)?;
            let name = real.file_name().and_then(|name| name.to_str());
            let name = name
                .ok_or_else(|| format!("{shown} has no name"))?
                .to_owned();
            check_name(&name)?;
            if !is_open(&real, &own, denied.as_deref(), cwd.as_deref()) {
                return Err(format!("{shown} is closed to this session"));
            }
            let files = Folder::read(&real)?;
            // A folder on the way can have become a link meanwhile.
            if fs::canonicalize(&real).map_err(cannot)? != real {
                return Err(format!("{shown} changed while it was read"));
            }
            Ok((name, files))
        });
        read.await.map_err(Error::Invalid)
    }
}

/// Whether commands of the session may read `real`.
fn is_open(
    real: &Path,
    own: &Path,
    denied: Option<&[std::path::PathBuf]>,
    cwd: Option<&Path>,
) -> bool {
    let own = fs::canonicalize(own)
        .ok()
        .filter(|own| real.starts_with(own));
    let opened = |denied: &Path| own.as_ref().is_some_and(|own| own.starts_with(denied));
    match denied {
        // Also when something below it is closed: that would be read with it.
        Some(denied) => !denied.iter().any(|denied| {
            (real.starts_with(denied) && !opened(denied)) || denied.starts_with(real)
        }),
        None => own.is_some() || cwd.is_some_and(|cwd| real.starts_with(cwd)),
    }
}

/// Say what came of it where the owner sees it.
fn tell(session: &dyn SessionOps, text: &str) {
    if let Some(ctx) = session.plugin_ctx(ID) {
        ctx.notice(NoticeKind::Feedback, text);
    }
}

/// The session of `invocation`, when it is one in which the owner can be asked.
fn attended(invocation: &Invocation) -> std::result::Result<&dyn SessionOps, String> {
    let session = invocation.session.as_deref();
    let session = session.ok_or("no session is hosting this command")?;
    if session.depth() > 0 {
        return Err("an agent cannot try or add a widget; say so in your answer".to_owned());
    }
    if session.automation().is_some() {
        return Err("a run of an automation cannot try or add a widget".to_owned());
    }
    Ok(session)
}

/// Asks from the call that the model waits for.
struct InCall<'a>(&'a mut CommandIo);

#[async_trait]
impl Asker for InCall<'_> {
    async fn ask(&mut self, question: &QuestionRequest) -> Result<Option<QuestionReply>> {
        match self.0.ask_question(question).await? {
            Asked::Declined => Ok(None),
            asked => asked.answer().map(Some),
        }
    }
}

#[async_trait]
impl Command for WidgetCommand {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new(NAME, SUMMARY, format!("{USAGE}\n\n{HELP}"))
            .with_subcommand("check", CHECK)
            .with_subcommand("add", ADD)
            .unlisted()
    }

    fn requires_owner(&self) -> bool {
        true
    }

    /// Only once the owner used the word. Until then a program of theirs with this name runs
    /// as always.
    fn available(&self) -> bool {
        self.0.offered.load(Ordering::SeqCst)
    }

    /// What is asked is the owner's to decide, and nothing changes before that.
    fn honors_read_only(&self) -> bool {
        true
    }

    async fn effect(&self, _argv: &[String]) -> CommandEffect {
        CommandEffect::Session
    }

    /// It does its work inside Servo, and what it starts is held to the session's own network.
    fn has_network(&self) -> bool {
        false
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let session = invocation.session.clone();
        let redact = |text: &str| match &session {
            Some(session) => session.redact_text(text),
            None => text.to_owned(),
        };
        match self.answer(&invocation, &mut io).await {
            Ok(said) => {
                say(io.stdout(), &redact(&said.text)).await;
                Ok(said.code)
            }
            Err(error) => {
                let message = redact(error.message());
                say(io.stderr(), &format!("widget: {message}\n")).await;
                Ok(match error {
                    Error::Invalid(_) => 2,
                    _ => 1,
                })
            }
        }
    }
}

/// The name of the command.
const NAME: &str = "widget";

async fn say(out: &mut (dyn AsyncWrite + Send + Unpin), text: &str) {
    // The caller can have closed its end, and then nobody is left to tell.
    let _ = out.write_all(text.as_bytes()).await;
    let _ = out.flush().await;
}

#[cfg(test)]
mod tests;
