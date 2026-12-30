//! The `/reflect` slash command.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_sdk::{
    CommandActivity, FrontendServices, Memories, MemoryProblem, NoticeKind, OpenPage, PastSession,
    Result, SessionHandle, SessionId, SlashCommand, StoredSession, SwitchTo,
};
use tokio::time::MissedTickBehavior;

use crate::page::{self, Look, Redact};
use crate::pass::Reflection;
use crate::setup;

const SUMMARY: &str = "Look through what Servo learned from finished sessions.";
const DETAILS: &str = "When nothing has happened in a session for a few hours, Servo reads it again \
     in the background and keeps what would have made it go better as [memories](/memory): what \
     you had to correct or told it, and commands that only worked another way.\n\n\
     - `u` undoes a change to a memory, for good\n\
     - `o` opens the session that a memory came from\n\
     - `s`, or `/reflect setup`, turns it on or off and sets the model, how often it looks, and \
     what it may cost\n\n\
     What you typed yourself or what commands showed is saved at once. What may weaken security, \
     and anything that only the model said, waits for you in `/memory`.";

/// How often the notes are read again while the page is up.
const REFRESH: Duration = Duration::from_secs(2);

pub(crate) enum ReflectSlash {
    On(Arc<Reflection>),
    /// The owner did not trust the project.
    Refused,
}

#[async_trait]
impl SlashCommand for ReflectSlash {
    fn name(&self) -> &str {
        "reflect"
    }

    fn summary(&self) -> &str {
        SUMMARY
    }

    fn usage(&self) -> &str {
        "[setup]"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Opening reflection")
    }

    fn opens(&self) -> bool {
        true
    }

    fn details(&self) -> &str {
        DETAILS
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let tell = |text: &str| services.notice(NoticeKind::Feedback, text);
        let is_setup = match args.trim() {
            "" => false,
            "setup" => true,
            _ => {
                tell("/reflect opens a page, and /reflect setup sets it up");
                return Ok(());
            }
        };
        let Self::On(reflection) = self else {
            tell(
                "Reflection is off here because you did not trust this project. Run servo trust \
                 grant in its folder, then restart servo",
            );
            return Ok(());
        };
        if reflection.memories.store().is_none() {
            tell(
                "Reflection keeps what it learns as memories, and memory is off. Set \
                 memory.disabled to false",
            );
            return Ok(());
        }
        if is_setup {
            return setup::run(reflection, services, &session).await;
        }
        let own = session.id();
        let redacts = Arc::clone(&session);
        let redact: Arc<Redact> = Arc::new(move |text: &str| redacts.redact_text(text));
        let mut up = Up {
            reflection: Arc::clone(reflection),
            session,
            redact,
            sessions: Vec::new(),
        };
        if let Err(why) = up.list().await {
            tell(&(up.redact)(&format!(
                "The sessions could not be read: {why}"
            )));
            return Ok(());
        }
        let look = match up.look().await {
            Ok(look) => look,
            Err(problem) => {
                tell(&(up.redact)(&problem.to_string()));
                return Ok(());
            }
        };
        let Ok(page) = services.open_page(look.page()).await else {
            services.print(&look.text());
            return Ok(());
        };
        let left = up.attend(page.as_ref(), services, look).await;
        drop(page);
        match left {
            Some(session) if session == own => tell("It came from this session"),
            Some(session) => {
                let stored = StoredSession::new(session.to_string());
                services.switch_to(SwitchTo::Stored(stored)).await?;
            }
            None => {}
        }
        Ok(())
    }
}

struct Up {
    reflection: Arc<Reflection>,
    session: Arc<dyn SessionHandle>,
    redact: Arc<Redact>,
    sessions: Vec<PastSession>,
}

impl Up {
    async fn list(&mut self) -> Result<()> {
        self.sessions = self.session.past_sessions()?.list().await?;
        Ok(())
    }

    async fn look(&self) -> std::result::Result<Look, MemoryProblem> {
        let memories = match self.reflection.memories.store() {
            Some(store) => store.read().await?,
            None => Memories::default(),
        };
        let redact = Arc::clone(&self.redact);
        Ok(Look::new(
            &self.reflection,
            &self.sessions,
            &memories,
            redact,
        ))
    }

    /// Do what the owner asks for until they close the page or want to see a session, whose
    /// id this returns.
    async fn attend(
        &mut self,
        page: &dyn OpenPage,
        services: &dyn FrontendServices,
        mut look: Look,
    ) -> Option<SessionId> {
        let mut changes = self.reflection.hub.changes();
        let mut tick = tokio::time::interval(REFRESH);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        tick.reset();
        loop {
            let act = tokio::select! {
                act = page.next() => Some(act?),
                _ = changes.changed() => None,
                _ = tick.tick() => None,
            };
            let said = match &act {
                None => None,
                Some(act) => {
                    let row = act.row().unwrap_or_default();
                    match act.action.as_str() {
                        page::OPEN => match look.session(row) {
                            Some(session) => return Some(session.id.clone()),
                            None => None,
                        },
                        page::SETUP => {
                            let reflection = Arc::clone(&self.reflection);
                            let done = setup::run(&reflection, services, &self.session).await;
                            let latest = self.reflection.hub.lock().latest.clone();
                            self.reflection = latest.unwrap_or(reflection);
                            done.err().map(|error| error.to_string())
                        }
                        page::UNDO => match look.memory(row) {
                            Some(name) => self.undo(name).await,
                            None => None,
                        },
                        _ => None,
                    }
                }
            };
            if let Ok(now) = self.look().await
                && !now.is_same(&look)
            {
                page.show(now.page());
                look = now;
            }
            if let Some(said) = said.filter(|said| !said.is_empty()) {
                page.say(&(self.redact)(&said));
            }
        }
    }

    async fn undo(&self, name: &str) -> Option<String> {
        let store = self.reflection.memories.store()?;
        Some(match store.undo(name).await {
            Ok(()) => format!("Undid it. Reflection does not change {name} that way again"),
            Err(problem) => problem.to_string(),
        })
    }
}

#[cfg(test)]
mod tests;
