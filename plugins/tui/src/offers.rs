//! What the command on the line offers for its arguments, asked while the person
//! types and answered beside the loop.

use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use async_trait::async_trait;
use futures::FutureExt;
use futures::future::BoxFuture;
use servo_agent_plugin_sdk::{
    CommandDoc, Completion, CompletionKind, ConfigAdmin, Error, FrontendHost, FrontendServices,
    PickItem, PluginAdmin, Result, SessionControl, SessionHandle, Sessions, SlashCommandEntry,
    StorageAdmin, SwitchTo, Switched, UpdateAdmin, WorktreeAdmin,
};

use crate::commands::stored;
use crate::menu::{Candidate, Kind, Offered};

/// The one question out at a time, and the line it was about.
#[derive(Default)]
pub(crate) struct Offers {
    asked: Option<(String, String)>,
    waiting: Option<BoxFuture<'static, Vec<Completion>>>,
}

impl Offers {
    /// Ask about `line`, the command and its arguments, unless it was asked
    /// about already or an answer for this command is still on its way. A
    /// command with a question out is asked again once that lands, so a fast
    /// typist never has more than one walk behind them.
    ///
    /// `ask` is what the question is put with, `None` when no command answers to
    /// the name.
    pub(crate) fn follow(
        &mut self,
        line: Option<(&str, &str)>,
        ask: impl FnOnce(&str, &str) -> Option<BoxFuture<'static, Vec<Completion>>>,
    ) {
        let Some((name, args)) = line else {
            *self = Self::default();
            return;
        };
        let same_command = self.asked.as_ref().is_some_and(|(asked, _)| asked == name);
        if same_command
            && (self.waiting.is_some()
                || self.asked.as_ref().is_some_and(|(_, asked)| asked == args))
        {
            return;
        }
        self.asked = Some((name.to_owned(), args.to_owned()));
        self.waiting = ask(name, args);
    }

    /// Whether an answer is on its way.
    pub(crate) fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    /// The next answer, as the list's rows. With no question out this never
    /// resolves.
    pub(crate) async fn landed(&mut self) -> Offered {
        let Some(waiting) = self.waiting.as_mut() else {
            return std::future::pending().await;
        };
        // Held in `self` while it is polled, so a `select` that drops this call
        // for another arm leaves the question where it was.
        let answered = waiting.await;
        self.waiting = None;
        let name = self.asked.as_ref().map(|(name, _)| name.clone());
        Offered {
            name: name.unwrap_or_default(),
            rows: answered.into_iter().map(row).collect(),
        }
    }
}

/// One answer as the list draws it: control characters never reach the screen or
/// the line.
pub(crate) fn row(completion: Completion) -> Candidate {
    let safe = |text: &str| servo_agent_plugin_sdk::display_safe(text).replace('\n', " ");
    Candidate {
        needs_more: false,
        name: safe(&completion.value),
        summary: safe(&completion.detail),
        aliases: Vec::new(),
        kind: match completion.kind {
            Some(CompletionKind::Input) => Kind::Input,
            Some(CompletionKind::File) => Kind::InputFile,
            _ => Kind::Argument,
        },
        inputs: Vec::new(),
        label: completion.label.as_deref().map(safe),
        state: completion.state,
    }
}

/// The question `command` is asked about `args`, run where the loop can poll it.
pub(crate) fn ask(
    command: Arc<SlashCommandEntry>,
    args: String,
    services: Reading,
    session: Arc<dyn SessionHandle>,
) -> BoxFuture<'static, Vec<Completion>> {
    Box::pin(async move {
        let answering = async {
            let offered = command.completions(&args, &services, Arc::clone(&session));
            let offered = offered.await;
            match services.host.library() {
                Some(library) if command.name() == crate::commands::SESSIONS[0] => {
                    stored::offers(&args, &services, &*library, &session.id(), offered).await
                }
                _ => offered,
            }
        };
        // A plugin's panic costs its list and not the surface.
        AssertUnwindSafe(answering)
            .catch_unwind()
            .await
            .unwrap_or_default()
    })
}

/// What a command completing its arguments is given: the host's data, and none
/// of the screen.
pub(crate) struct Reading {
    pub(crate) host: FrontendHost,
    pub(crate) docs: Vec<CommandDoc>,
}

#[async_trait]
impl FrontendServices for Reading {
    fn print(&self, _: &str) {}

    async fn ask(&self, _: &str) -> Result<String> {
        Ok(String::new())
    }

    async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
        Ok(None)
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        self.host.sessions()
    }

    fn control(&self) -> Option<Arc<dyn SessionControl>> {
        self.host.control()
    }

    fn config(&self) -> Option<Arc<dyn ConfigAdmin>> {
        self.host.config()
    }

    fn plugins(&self) -> Option<Arc<dyn PluginAdmin>> {
        self.host.plugins()
    }

    fn worktrees(&self) -> Option<Arc<dyn WorktreeAdmin>> {
        self.host.worktrees()
    }

    fn storage(&self) -> Option<Arc<dyn StorageAdmin>> {
        self.host.storage()
    }

    fn updates(&self) -> Option<Arc<dyn UpdateAdmin>> {
        self.host.updates()
    }

    async fn switch_to(&self, _: SwitchTo) -> Result<Switched> {
        Err(Error::Invalid(
            "completing a command's arguments opens no session".to_owned(),
        ))
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        self.docs.clone()
    }

    fn quit(&self) {}
}

#[cfg(test)]
mod tests;
