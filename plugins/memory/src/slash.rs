//! The `/memory` slash command.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, FrontendServices, ListFilter, NoticeKind, Result, SessionHandle, SlashCommand,
    StoredSession, SwitchTo,
};

use crate::Memory;
use crate::page::{self, Look, Redact};

const SUMMARY: &str = "Look through what Servo remembers, and edit, approve, or undo it.";
const DETAILS: &str = "Shows the memories of this project and those for every project, each \
     beside what it says and where it is from.\n\n\
     - `e` edits a memory in your editor, which makes it yours: Servo no longer changes it\n\
     - `d` removes one, and `u` undoes the last change to it\n\
     - `i` marks one as important, so that new sessions start with it first\n\
     - `m` moves one between this project and every project\n\
     - `o` opens the session it came from\n\n\
     With `memory.approve` set, what Servo wants to remember waits here for you. What \
     Reflection learned in a way that may weaken security always does.";

/// The most sessions that are looked through for the title of one.
const SESSIONS: usize = 1_000;

pub(crate) enum MemorySlash {
    On(Arc<Memory>),
    /// The owner did not trust the project.
    Refused,
}

#[async_trait]
impl SlashCommand for MemorySlash {
    fn name(&self) -> &str {
        "memory"
    }

    fn summary(&self) -> &str {
        SUMMARY
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Opening memories")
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
        if !args.trim().is_empty() {
            tell("/memory takes nothing more; press / there to search");
            return Ok(());
        }
        let Self::On(memory) = self else {
            tell(
                "Memory is off here because you did not trust this project. Run servo trust grant \
                 in its folder, then restart servo",
            );
            return Ok(());
        };
        let own = session.id().to_string();
        let redact: Arc<Redact> = Arc::new(move |text: &str| session.redact_text(text));
        let sessions = services.sessions();
        let listed = sessions.list(ListFilter::all().with_limit(SESSIONS));
        // Without titles the page has the ids.
        let titles: HashMap<String, String> = listed.await.map_or_else(
            |_| HashMap::new(),
            |listing| {
                let titled = listing.entries.into_iter();
                titled
                    .filter_map(|meta| Some((meta.id.to_string(), meta.title?)))
                    .collect()
            },
        );
        let read = {
            let (memory, redact) = (Arc::clone(memory), Arc::clone(&redact));
            tokio::task::spawn_blocking(move || Look::read(&memory.store, Arc::new(titles), redact))
        };
        let look = match read.await {
            Ok(Ok(look)) => look,
            Ok(Err(problem)) => {
                tell(&redact(&page::trouble(&problem)));
                return Ok(());
            }
            Err(error) => {
                tell(&redact(&format!("The memories could not be read: {error}")));
                return Ok(());
            }
        };
        let Ok(up) = services.open_page(look.page()).await else {
            services.print(&look.text());
            return Ok(());
        };
        match page::attend(up, memory, look).await {
            Some(session) if session == own => tell("It came from this session"),
            Some(session) => {
                services
                    .switch_to(SwitchTo::Stored(StoredSession::new(session)))
                    .await?;
            }
            None => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
