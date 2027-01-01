//! Starting an agent from the `/agents` screen, by the command that starts one.
//!
//! What agents a person set up is known to the plugin that has them, and so is how one is
//! started. The line is the one the person would type, and what the command says of it
//! goes to the screen and not to the transcript.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandDoc, Error, FrontendServices, HelpEntry, NoticeKind, PickItem, Result, SessionHandle,
    Sessions, SwitchTo, Switched,
};

use crate::commands::AGENTS;
use crate::frontend::route;
use crate::surface::Shared;

/// The agents a person set up, as the command that starts them has them. There are none
/// without it.
pub(crate) fn offered(shared: &Shared) -> Vec<HelpEntry> {
    let section = shared
        .find(AGENTS)
        .and_then(|command| command.help_section());
    let entries = section.map(|section| section.entries).unwrap_or_default();
    // One with nothing to type cannot be started by typing it.
    let starts = |entry: &HelpEntry| !entry.insert.trim().is_empty();
    entries.into_iter().filter(starts).collect()
}

/// Run `line`, and return what the command said once it has started an agent.
pub(crate) async fn run(
    shared: Arc<Shared>,
    session: Arc<dyn SessionHandle>,
    line: String,
) -> Result<String> {
    let running = tokio::spawn(async move {
        let (name, args) = route(&line);
        let Some(command) = shared.find(&name) else {
            return Err(Error::Invalid(format!("there is no /{name}")));
        };
        let heard = Heard {
            shared: &shared,
            said: Mutex::default(),
        };
        command.run(args, &heard, session).await?;
        let said = heard.said().clone();
        match said.done {
            true => Ok(said.text),
            false => Err(Error::Other(said.text)),
        }
    });
    match running.await {
        Ok(said) => said,
        Err(_) => Err(Error::Other("the command stopped unexpectedly".to_owned())),
    }
}

#[derive(Clone, Default)]
struct Said {
    text: String,
    /// Whether the command did what it was for.
    done: bool,
}

/// What the command is given: the surface, but for what it says, which is kept here.
struct Heard<'a> {
    shared: &'a Shared,
    said: Mutex<Said>,
}

impl Heard<'_> {
    fn said(&self) -> MutexGuard<'_, Said> {
        self.said.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[async_trait]
impl FrontendServices for Heard<'_> {
    fn print(&self, markdown: &str) {
        let mut said = self.said();
        if !said.text.is_empty() {
            said.text.push('\n');
        }
        said.text.push_str(markdown);
    }

    fn notice(&self, _kind: NoticeKind, message: &str) {
        self.print(message);
    }

    fn done(&self) {
        self.said().done = true;
    }

    async fn ask(&self, question: &str) -> Result<String> {
        self.shared.ask(question).await
    }

    async fn pick(&self, title: &str, items: Vec<PickItem>) -> Result<Option<usize>> {
        self.shared.pick(title, items).await
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        self.shared.sessions()
    }

    async fn switch_to(&self, to: SwitchTo) -> Result<Switched> {
        self.shared.switch_to(to).await
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        self.shared.slash_docs()
    }

    fn quit(&self) {
        self.shared.quit();
    }
}
