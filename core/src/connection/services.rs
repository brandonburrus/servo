//! What a slash command does to the surface it was typed at, over a connection.

use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use servo_agent_sdk::protocol::connection::{
    Aside, Call, Print, Progress, ShowPage, SlashEnded, SlashOutcome,
};
use servo_agent_sdk::{
    AskParams, CommandDoc, ConfigAdmin, Error, FrontendServices, NoticeKind, Page, PickItem,
    PickParams, PluginAdmin, Result, SessionControl, SessionSurfaces, Sessions, StorageAdmin,
    SubmitParams, SwitchTo, Switched, WarnParams, Warning, WorktreeAdmin,
};

use super::link::{Link, Unanswered};
use super::placing::Ready;
use super::server::Shared;

/// The surface at the other end of `link`, for one slash command.
pub(super) struct Services {
    link: Arc<Link>,
    /// The host of the session it runs in.
    host: Arc<Shared>,
    /// The one its client is connected to, which can be another.
    typed_at: Arc<Shared>,
    /// Held while it is at work, so that no other session takes the place of its own.
    stays: tokio::sync::Mutex<Option<Ready>>,
    /// Turns the command asked for, which are sent only if it succeeds.
    submitted: Mutex<Vec<String>>,
    /// Whether the command said that it did what was asked of it.
    done: AtomicBool,
}

impl Services {
    pub(super) fn new(link: Arc<Link>, typed_at: Arc<Shared>, ready: Ready) -> Self {
        Self {
            link,
            host: Arc::clone(&ready.host),
            typed_at,
            stays: tokio::sync::Mutex::new(Some(ready)),
            submitted: Mutex::default(),
            done: AtomicBool::new(false),
        }
    }

    /// Ask the person, who may take for ever, so what others send does not wait for that.
    /// If another session took the place of this one meanwhile, nobody answered.
    async fn ask_person<C: Call>(&self, call: &C) -> std::result::Result<C::Reply, Unanswered> {
        let mut stays = self.stays.lock().await;
        *stays = None;
        let answer = self.link.ask(call).await;
        let ready = self.typed_at.ready().await;
        let same = Arc::ptr_eq(&ready.host, &self.host);
        *stays = Some(ready);
        if same { answer } else { Err(Unanswered::Left) }
    }

    /// How the command ended, now that it has succeeded.
    pub(super) fn ended(&self) -> SlashEnded {
        SlashEnded::new(SlashOutcome::Done).with_done(self.done.load(Ordering::Relaxed))
    }

    /// Hand the client the turns the command asked for, now that it has succeeded.
    pub(super) fn send_submitted(&self) {
        let submitted = std::mem::take(
            &mut *self
                .submitted
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for text in submitted {
            self.link
                .tell(&SubmitParams::new(self.link.session(), text));
        }
    }
}

#[async_trait]
impl FrontendServices for Services {
    fn print(&self, markdown: &str) {
        self.link.tell(&Print::new(markdown));
    }

    fn warn(&self, warning: &Warning) {
        self.link.tell(&WarnParams::new(
            self.link.session(),
            &warning.message,
            &warning.hint,
        ));
    }

    fn notice(&self, kind: NoticeKind, message: &str) {
        self.link.tell(&Print::new(message).with_notice(Some(kind)));
    }

    fn progress(&self, kind: NoticeKind, message: &str) {
        self.link.tell(&Progress::new(kind, message));
    }

    /// It crosses with the answer: only a command that succeeded has done its work.
    fn done(&self) {
        self.done.store(true, Ordering::Relaxed);
    }

    fn submit(&self, text: String) -> Result<()> {
        self.submitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(text);
        Ok(())
    }

    /// The work runs here and the box is the client's, so closing the box, or losing
    /// the client, is what stops the work.
    async fn aside(&self, title: &str, reply: BoxFuture<'static, Result<String>>) -> Result<()> {
        let aside = Aside::new(self.link.number(), title);
        let aside_id = aside.aside_id;
        self.link.tell(&aside);
        let link = Arc::clone(&self.link);
        let work = tokio::spawn(async move {
            let said = AssertUnwindSafe(reply).catch_unwind().await;
            let aside = match said {
                Ok(Ok(text)) => aside.with_text(Some(text)),
                Ok(Err(error)) => aside.with_error(Some(error.to_string())),
                Err(_) => aside.with_error(Some("the command behind it panicked".to_owned())),
            };
            link.tell(&aside);
        });
        self.link.float(aside_id, work.abort_handle());
        Ok(())
    }

    /// An empty answer is what a person who backs out gives, and a client that left or
    /// cannot ask gives the same.
    async fn ask(&self, question: &str) -> Result<String> {
        let asked = AskParams::new(self.link.session(), question);
        Ok(match self.ask_person(&asked).await {
            Ok(reply) => reply.answer,
            Err(_) => String::new(),
        })
    }

    async fn pick(&self, title: &str, items: Vec<PickItem>) -> Result<Option<usize>> {
        let rows = items.len();
        let asked = PickParams::new(self.link.session(), title, items);
        Ok(match self.ask_person(&asked).await {
            Ok(reply) => reply.index.filter(|index| *index < rows),
            Err(_) => None,
        })
    }

    async fn page(&self, page: Page) -> Result<()> {
        let page_id = self.link.number();
        let shown = ShowPage::new(page_id, &page);
        self.link.show(page_id, page);
        let closed = self.ask_person(&shown).await;
        self.link.hide(page_id);
        match closed {
            Ok(_) | Err(Unanswered::Left) => Ok(()),
            Err(Unanswered::Refused(error)) => Err(error),
        }
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        self.host.frontend.sessions()
    }

    fn control(&self) -> Option<Arc<dyn SessionControl>> {
        self.host.frontend.control()
    }

    fn surfaces(&self) -> Option<Arc<dyn SessionSurfaces>> {
        self.host.frontend.surfaces()
    }

    fn config(&self) -> Option<Arc<dyn ConfigAdmin>> {
        self.host.frontend.config()
    }

    fn plugins(&self) -> Option<Arc<dyn PluginAdmin>> {
        self.host.frontend.plugins()
    }

    fn worktrees(&self) -> Option<Arc<dyn WorktreeAdmin>> {
        self.host.frontend.worktrees()
    }

    fn storage(&self) -> Option<Arc<dyn StorageAdmin>> {
        self.host.frontend.storage()
    }

    /// The client opens it: a host has one session, and the client is what shows
    /// another.
    async fn switch_to(&self, to: SwitchTo) -> Result<Switched> {
        self.link
            .ask(&to)
            .await
            .map_err(|unanswered| match unanswered {
                Unanswered::Refused(error) => error,
                Unanswered::Left => {
                    Error::Other("the surface left before it could show a session".to_owned())
                }
            })
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        self.host.surfaces.docs()
    }

    fn quit(&self) {
        self.warn(&Warning::new(
            "this command cannot close the surface it was typed at",
            "close it from the surface itself",
        ));
    }
}
