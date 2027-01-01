//! What a slash command does to the surface it was typed at, over a connection.

use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use servo_agent_plugin_sdk::protocol::connection::{
    Aside, AskOnPage, Call, ChangePage, FillIn, FillPrompt, PickModel, Print, Progress, SayOnPage,
    SetUpProvider, ShowAgent, ShowPage, SlashEnded, SlashOutcome,
};
use servo_agent_plugin_sdk::{
    AskParams, CommandDoc, ConfigAdmin, Error, FilledInputs, FrontendServices, InputForm,
    ModelOffers, ModelPick, NoticeKind, OpenPage, Page, PageAct, PageAnswer, PageQuestion,
    PickItem, PickParams, PluginAdmin, ProviderAdmin, Result, SessionControl, SessionId,
    SessionSurfaces, Sessions, StorageAdmin, SubmitParams, SwitchTo, Switched, UpdateAdmin,
    WarnParams, Warning, WorktreeAdmin,
};
use tokio::sync::mpsc;

use super::link::{Act, Link, Unanswered};
use super::placing::Ready;
use super::server::Shared;

/// The surface at the other end of `link`, for one slash command.
pub(super) struct Services {
    link: Arc<Link>,
    /// The host of the session it runs in.
    host: Arc<Shared>,
    person: Arc<Person>,
    /// Turns the command asked for, which are sent only if it succeeds.
    /// What is sent once the command is over, each with the line that is shown for it.
    submitted: Mutex<Vec<(String, Option<String>)>>,
    /// What the command has for the person to go on typing, sent like those.
    fill: Mutex<Option<FillPrompt>>,
    /// Whether the command said that it did what was asked of it.
    done: AtomicBool,
}

impl Services {
    pub(super) fn new(link: Arc<Link>, typed_at: Arc<Shared>, ready: Ready) -> Self {
        Self {
            link,
            host: Arc::clone(&ready.host),
            person: Arc::new(Person {
                host: Arc::clone(&ready.host),
                typed_at,
                stays: tokio::sync::Mutex::new(Some(ready)),
            }),
            submitted: Mutex::default(),
            fill: Mutex::default(),
            done: AtomicBool::new(false),
        }
    }

    /// Ask the person. If another session took the place of this one meanwhile, nobody
    /// answered.
    async fn ask_person<C: Call>(&self, call: &C) -> std::result::Result<C::Reply, Unanswered> {
        let answer = self.person.wait(self.link.ask(call)).await;
        answer.unwrap_or(Err(Unanswered::Left))
    }

    /// How the command ended, now that it has succeeded.
    pub(super) fn ended(&self) -> SlashEnded {
        SlashEnded::new(SlashOutcome::Done).with_done(self.done.load(Ordering::Relaxed))
    }

    /// Hand the client the turns and the text the command asked for, now that it has
    /// succeeded.
    pub(super) fn send_submitted(&self) {
        let submitted = std::mem::take(
            &mut *self
                .submitted
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for (text, line) in submitted {
            self.link
                .tell(&SubmitParams::new(self.link.session(), text).with_line(line));
        }
        if let Some(text) = lock(&self.fill).take() {
            self.link.tell(&text);
        }
    }
}

/// The person a command waits for.
struct Person {
    /// The host of the session the command runs in.
    host: Arc<Shared>,
    /// The one its client is connected to, which can be another.
    typed_at: Arc<Shared>,
    /// Held while the command is at work, so that no other session takes the place of its
    /// own.
    stays: tokio::sync::Mutex<Option<Ready>>,
}

impl Person {
    /// Wait for `answer`. They may take for ever, so what others send does not wait for
    /// that. Nothing when another session took the place of the command's meanwhile.
    async fn wait<T>(&self, answer: impl Future<Output = T>) -> Option<T> {
        *self.stays.lock().await = None;
        let answer = answer.await;
        let mut stays = self.stays.lock().await;
        // Another wait of the command can have ended before this one did.
        let ready = match stays.take() {
            Some(ready) => ready,
            None => self.typed_at.ready().await,
        };
        let same = Arc::ptr_eq(&ready.host, &self.host);
        *stays = Some(ready);
        same.then_some(answer)
    }
}

/// A page that the client shows while the command goes on.
struct Opened {
    link: Arc<Link>,
    person: Arc<Person>,
    page_id: u64,
    acts: tokio::sync::Mutex<mpsc::UnboundedReceiver<Act>>,
    /// What came for a [`next`](OpenPage::next) that was dropped before it could say so.
    came: Mutex<Option<Act>>,
    /// What the command does now, until it asks for the next.
    doing: Mutex<Option<Act>>,
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

#[async_trait]
impl OpenPage for Opened {
    async fn next(&self) -> Option<PageAct> {
        lock(&self.doing).take();
        let came = async {
            let mut acts = self.acts.lock().await;
            if lock(&self.came).is_none() {
                let act = acts.recv().await;
                *lock(&self.came) = act;
            }
        };
        self.person.wait(came).await?;
        let act = lock(&self.came).take()?;
        let said = act.act.clone();
        *lock(&self.doing) = Some(act);
        Some(said)
    }

    async fn ask(&self, question: PageQuestion) -> Option<PageAnswer> {
        let field = question.field.as_ref();
        let preview = field.and_then(|field| field.preview.clone());
        self.link.previews(self.page_id, preview);
        let asked = AskOnPage::new(self.page_id, question);
        self.person.wait(self.link.ask(&asked)).await?.ok()?.answer
    }

    fn show(&self, page: Page) {
        let change = ChangePage::new(self.page_id, &page);
        if self.link.change(self.page_id, page) {
            self.link.tell(&change);
        }
    }

    fn say(&self, text: &str) {
        self.link.tell(&SayOnPage::new(self.page_id, text));
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        if self.link.hide(self.page_id) {
            self.link.tell(&ChangePage::close(self.page_id));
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
            .push((text, None));
        Ok(())
    }

    fn submit_as(&self, text: String, line: String) -> Result<()> {
        lock(&self.submitted).push((text, Some(line)));
        Ok(())
    }

    /// Whether the field is free is the client's to say, once it has the text.
    fn paste_prompt(&self, text: &str) -> Result<()> {
        *lock(&self.fill) = Some(FillPrompt::new(text).with_pasted(true));
        Ok(())
    }

    fn fill_prompt(&self, text: &str) -> Result<()> {
        *lock(&self.fill) = Some(FillPrompt::new(text));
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
            let said =
                said.unwrap_or_else(|_| Err(Error::Other("the command behind it panicked".into())));
            let aside = match said {
                Ok(text) => aside.with_text(Some(text)),
                Err(error) => aside.with_error(Some(error.envelope())),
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

    async fn pick_model(&self, offers: ModelOffers) -> Result<Option<ModelPick>> {
        match self.ask_person(&PickModel::new(offers)).await {
            Ok(reply) => Ok(reply.pick),
            Err(Unanswered::Left) => Ok(None),
            Err(Unanswered::Refused(error)) => Err(error),
        }
    }

    async fn add_provider(&self) -> Result<Option<String>> {
        match self.ask_person(&SetUpProvider::default()).await {
            Ok(chosen) => Ok(chosen.name),
            Err(Unanswered::Left) => Ok(None),
            Err(Unanswered::Refused(error)) => Err(error),
        }
    }

    /// A client that left has sent nothing.
    async fn fill_in(&self, form: InputForm) -> Result<FilledInputs> {
        match self.ask_person(&FillIn::new(form)).await {
            Ok(filled) => Ok(filled),
            Err(Unanswered::Left) => Ok(FilledInputs::default()),
            Err(Unanswered::Refused(error)) => Err(error),
        }
    }

    async fn show_agent(&self, agent: &SessionId) -> Result<()> {
        match self.ask_person(&ShowAgent::new(agent.clone())).await {
            Ok(_) | Err(Unanswered::Left) => Ok(()),
            Err(Unanswered::Refused(error)) => Err(error),
        }
    }

    async fn page(&self, page: Page) -> Result<()> {
        let page_id = self.link.number();
        let shown = ShowPage::new(page_id, &page);
        self.link.show(page_id, page, None);
        let closed = self.ask_person(&shown).await;
        self.link.hide(page_id);
        match closed {
            Ok(_) | Err(Unanswered::Left) => Ok(()),
            Err(Unanswered::Refused(error)) => Err(error),
        }
    }

    async fn open_page(&self, page: Page) -> Result<Box<dyn OpenPage>> {
        let page_id = self.link.number();
        let shown = ShowPage::new(page_id, &page).with_open(true);
        let (tell, acts) = mpsc::unbounded_channel();
        self.link.show(page_id, page, Some(tell));
        let link = Arc::clone(&self.link);
        // The client answers once the page is closed, which is all there is to hear.
        let mut closed = Box::pin(async move {
            let _ = link.ask(&shown).await;
            link.hide(page_id);
        });
        // The page is asked for here, so that it is before whatever is said of it.
        if closed.as_mut().now_or_never().is_none() {
            tokio::spawn(closed);
        }
        Ok(Box::new(Opened {
            link: Arc::clone(&self.link),
            person: Arc::clone(&self.person),
            page_id,
            acts: tokio::sync::Mutex::new(acts),
            came: Mutex::default(),
            doing: Mutex::default(),
        }))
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

    fn providers(&self) -> Option<Arc<dyn ProviderAdmin>> {
        self.host.frontend.providers()
    }

    fn worktrees(&self) -> Option<Arc<dyn WorktreeAdmin>> {
        self.host.frontend.worktrees()
    }

    fn storage(&self) -> Option<Arc<dyn StorageAdmin>> {
        self.host.frontend.storage()
    }

    fn updates(&self) -> Option<Arc<dyn UpdateAdmin>> {
        self.host.frontend.updates()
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
