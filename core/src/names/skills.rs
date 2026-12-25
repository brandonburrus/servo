//! The skills a message names, loaded as their slash commands load them.

use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock, Weak};

use async_trait::async_trait;
use futures::FutureExt as _;
use servo_agent_sdk::{
    CommandDoc, CreateOpts, EndReason, Error, ForkOpts, Forked, FrontendServices, ListFilter,
    Listing, Opened, PickItem, Result, ResumeOpts, SessionHandle, Sessions, SlashCommandEntry,
    SwitchTo, Switched, Warning,
};
use tokio_util::sync::CancellationToken;

use crate::child::EXECUTING;
use crate::hooks::panic_message;

/// What a slash command that is a skill says it is.
const KIND: &str = "Skill";

/// The skills of a session, for the task that runs its turns and for the handles that
/// take messages for it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Skills {
    /// The session's slash commands, of which some are skills.
    commands: Arc<RwLock<Vec<Arc<SlashCommandEntry>>>>,
    /// The session, as the command of a skill is given it. Weak, because the session's
    /// own task holds this.
    session: Arc<OnceLock<Weak<dyn SessionHandle>>>,
}

/// The skills of one session are themselves, whatever they are at the moment.
impl PartialEq for Skills {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.commands, &other.commands)
    }
}

impl Eq for Skills {}

impl Skills {
    /// Find skills among `commands` from here on.
    pub(crate) fn replace(&self, commands: Vec<Arc<SlashCommandEntry>>) {
        *self
            .commands
            .write()
            .unwrap_or_else(PoisonError::into_inner) = commands;
    }

    /// Those among `commands` instead, loaded for the same session.
    pub(super) fn among(&self, commands: Vec<Arc<SlashCommandEntry>>) -> Self {
        Self {
            commands: Arc::new(RwLock::new(commands)),
            session: Arc::clone(&self.session),
        }
    }

    /// Load skills for `session` from here on.
    pub(crate) fn load_for(&self, session: Weak<dyn SessionHandle>) {
        let _ = self.session.set(session);
    }

    /// The skill a person calls `name`.
    pub(crate) fn find(&self, name: &str) -> Option<Arc<SlashCommandEntry>> {
        let commands = self.commands.read().unwrap_or_else(PoisonError::into_inner);
        let named = |entry: &&Arc<SlashCommandEntry>| {
            entry.kind() == Some(KIND)
                && (entry.name().eq_ignore_ascii_case(name)
                    || entry
                        .aliases()
                        .iter()
                        .any(|alias| alias.eq_ignore_ascii_case(name)))
        };
        commands.iter().find(named).cloned()
    }

    /// What each of `names` has for the model, in order and each once, or why one of them
    /// has nothing. `None` when `cancel` came first.
    pub(crate) async fn load(
        &self,
        names: &[&str],
        cancel: &CancellationToken,
    ) -> Option<Result<Vec<String>, Warning>> {
        let mut loaded: Vec<String> = Vec::new();
        let mut turns = Vec::new();
        for name in names {
            let Some(skill) = self.find(name) else {
                let gone = Warning::new(
                    unsent(name, "there is no such skill any more"),
                    "type / to see the skills there are, then send the message again",
                );
                return Some(Err(gone));
            };
            if loaded.iter().any(|name| name == skill.name()) {
                continue;
            }
            loaded.push(skill.name().to_owned());
            match self.run(skill, cancel).await? {
                Ok(submitted) => turns.extend(submitted),
                Err(warning) => return Some(Err(warning)),
            }
        }
        Some(Ok(turns))
    }

    /// Run the command of `skill`, and answer with what it submits.
    ///
    /// Beside the runtime, since a skill is read from files without asking whether that
    /// blocks. A command that waits is dropped when `cancel` comes.
    async fn run(
        &self,
        skill: Arc<SlashCommandEntry>,
        cancel: &CancellationToken,
    ) -> Option<Result<Vec<String>, Warning>> {
        let Some(session) = self.session.get().and_then(Weak::upgrade) else {
            let gone = Warning::new(
                unsent(skill.name(), "the session is closing"),
                "resume the session, then send the message again",
            );
            return Some(Err(gone));
        };
        let stopped = cancel.clone();
        let running = tokio::task::spawn_blocking(move || {
            let turns = Turns::default();
            let id = session.id();
            let run = AssertUnwindSafe(EXECUTING.scope(id, skill.run("", &turns, session)));
            let ran = tokio::runtime::Handle::current().block_on(async {
                tokio::select! {
                    biased;
                    () = stopped.cancelled() => None,
                    ran = run.catch_unwind() => Some(ran),
                }
            })?;
            let name = skill.name();
            let submitted = turns.0.into_inner().unwrap_or_else(PoisonError::into_inner);
            Some(match ran {
                Ok(Ok(())) if submitted.is_empty() => Err(Warning::new(
                    unsent(name, "it has nothing for the model"),
                    "check that the skill sends a turn, or send the message without it",
                )),
                Ok(Ok(())) => Ok(submitted),
                Ok(Err(error)) => Err(Warning::new(
                    unsent(name, error.message()),
                    "check the skill, then send the message again",
                )),
                Err(panic) => Err(Warning::new(
                    unsent(name, &format!("it panicked: {}", panic_message(&*panic))),
                    "disable or update the plugin that has the skill, then send the message again",
                )),
            })
        });
        tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            ran = running => ran.ok().flatten(),
        }
    }
}

fn unsent(name: &str, why: &str) -> String {
    format!("the message was not sent, because /{name} could not be loaded: {why}")
}

/// Keeps what a skill submits, for the message that names it.
///
/// Nobody is at it: a message can wait for hours before its turn starts, and the person
/// who sent it may have left, so a skill that wants more than to submit a turn is told
/// no.
#[derive(Default)]
struct Turns(Mutex<Vec<String>>);

fn cannot<T>(what: &str) -> Result<T> {
    Err(Error::Invalid(format!(
        "a skill named in a message cannot {what}"
    )))
}

#[async_trait]
impl FrontendServices for Turns {
    fn print(&self, _: &str) {}

    fn submit(&self, text: String) -> Result<()> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(text);
        Ok(())
    }

    async fn ask(&self, _: &str) -> Result<String> {
        cannot("ask a question")
    }

    async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
        cannot("offer a choice")
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        Arc::new(NoSessions)
    }

    async fn switch_to(&self, _: SwitchTo) -> Result<Switched> {
        cannot("switch sessions")
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    fn quit(&self) {}
}

struct NoSessions;

#[async_trait]
impl Sessions for NoSessions {
    async fn create(&self, _: CreateOpts) -> Result<Opened> {
        cannot("open a session")
    }

    async fn resume(&self, _: ResumeOpts) -> Result<Opened> {
        cannot("open a session")
    }

    async fn list(&self, _: ListFilter) -> Result<Listing> {
        cannot("list the sessions")
    }

    fn models(&self) -> Vec<String> {
        Vec::new()
    }

    async fn fork(&self, _: ForkOpts) -> Result<Forked> {
        cannot("copy a session")
    }

    async fn close(&self, _: Arc<dyn SessionHandle>, _: EndReason) -> Result<()> {
        cannot("close a session")
    }
}
