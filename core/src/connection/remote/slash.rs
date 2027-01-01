//! The slash commands of a session in another process.
//!
//! One runs in the host, and what it says and asks comes back to the surface it was typed
//! at. [`run`] is that surface's end: it calls the host, and serves what comes back with
//! the services the surface gave it, inside the one future that the surface awaits. So a
//! surface that knows what a command does by watching its future sees the same of a command
//! in the host as of one of its own.

use std::collections::HashMap;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use async_trait::async_trait;
use futures::future::BoxFuture;
use futures::stream::FuturesUnordered;
use futures::{FutureExt as _, StreamExt as _};
use servo_agent_plugin_sdk::protocol::connection::{
    ActOnPage, Aside, AskOnPage, Call, CancelSlash, ChangePage, CloseAside, Complete, FindInPage,
    ModelPicked, PageAnswered, PreviewAnswer, Print, ProviderChosen, ReadDetail, RunSlash,
    ShownContent, SlashEnded, SlashOutcome, SlashState,
};
use servo_agent_plugin_sdk::{
    AskResult, BrowserSource, CancellationToken, CommandActivity, CommandDoc, CommandSpec,
    Completion, EmptyResult, Error, FrontendServices, HelpSection, OpenPage, Page, PageAnswer,
    PagePart, PagePreview, PageQuestion, PageRow, PickResult, Result, SessionHandle, Sheet,
    SlashCommand, SlashCommandEntry, SlashCommandOptions, Warning,
};
use tokio::runtime::Handle;
use tokio::sync::{OwnedMutexGuard, mpsc, oneshot};
use tokio::task::AbortHandle;

use super::{RemoteSession, lost};
use crate::connection::client::{Client, HostSaid};

/// How soon a command that could not be cancelled yet is cancelled again.
const AGAIN: Duration = Duration::from_millis(50);

/// The commands of the host, as far as this surface has to do with them.
#[derive(Default)]
pub(super) struct Slash {
    stand_ins: Mutex<StandIns>,
    /// Held from when a command is run until the host has answered it, which can be long
    /// after the surface stopped waiting for it. A client has one at a time.
    turn: Arc<tokio::sync::Mutex<()>>,
    /// Where the command that runs hears what the host says of it.
    hears: Mutex<Option<mpsc::UnboundedSender<Said>>>,
    /// The asides that the surface shows and that have no answer yet.
    asides: Mutex<HashMap<u64, oneshot::Sender<Result<String>>>>,
    /// The call of the command that runs, which keeps the connection open.
    calling: Mutex<Option<AbortHandle>>,
    /// Whether the surface means to let go of the session.
    leaves: AtomicBool,
}

#[derive(Default)]
struct StandIns {
    /// Which list of the host's they stand for.
    of: u64,
    commands: Vec<Arc<SlashCommandEntry>>,
}

/// What a command hears.
enum Said {
    Host(Box<HostSaid>),
    Aside(Aside, oneshot::Receiver<Result<String>>),
}

impl Slash {
    /// The commands the host told of last, as the `told`th list of them. They stay the
    /// same objects until it tells of others, so that a surface can see whether it did.
    pub(super) fn commands(
        &self,
        session: &Weak<RemoteSession>,
        told: u64,
        commands: Option<&[SlashState]>,
    ) -> Vec<Arc<SlashCommandEntry>> {
        let mut made = lock(&self.stand_ins);
        if made.of != told {
            made.of = told;
            made.commands = commands
                .unwrap_or_default()
                .iter()
                .filter(|slash| {
                    let name = &slash.doc.name;
                    CommandSpec::is_valid_spelling(name)
                        || CommandSpec::is_valid_packaged_spelling(name)
                        || CommandSpec::is_valid_sourced_spelling(name)
                })
                .map(|slash| stand_in(session, slash.clone()))
                .collect();
        }
        made.commands.clone()
    }

    /// Give what the host said to the command it is said of, and hand back what is not.
    pub(super) fn take(&self, client: &Client, said: HostSaid) -> Option<HostSaid> {
        let said = match said {
            HostSaid::Aside(mut aside) => {
                let ended = match (aside.text.take(), aside.error.take()) {
                    (_, Some(error)) => Err(Error::from(error)),
                    (Some(text), None) => Ok(text),
                    (None, None) => return self.float(client, aside),
                };
                if let Some(shown) = lock(&self.asides).remove(&aside.aside_id) {
                    let _ = shown.send(ended);
                }
                return None;
            }
            HostSaid::Print(_)
            | HostSaid::Progress(_)
            | HostSaid::Warn(_)
            | HostSaid::Submit(_)
            | HostSaid::Fill(_)
            | HostSaid::Ask(..)
            | HostSaid::Pick(..)
            | HostSaid::PickModel(..)
            | HostSaid::SetUpProvider(..)
            | HostSaid::FillIn(..)
            | HostSaid::ShowAgent(..)
            | HostSaid::Page(..)
            | HostSaid::AskOnPage(..)
            | HostSaid::ChangePage(_)
            | HostSaid::SayOnPage(_)
            | HostSaid::Switch(..) => Said::Host(Box::new(said)),
            other => return Some(other),
        };
        match self.tell(said) {
            Some(Said::Host(unheard)) => Some(*unheard),
            _ => None,
        }
    }

    /// Show `aside`, or have the host stop the work behind it when nobody would see it.
    fn float(&self, client: &Client, aside: Aside) -> Option<HostSaid> {
        let id = aside.aside_id;
        let (answer, answered) = oneshot::channel();
        lock(&self.asides).insert(id, answer);
        if self.tell(Said::Aside(aside, answered)).is_some() {
            lock(&self.asides).remove(&id);
            close(client, id);
        }
        None
    }

    /// Tell the command that runs, or hand `said` back when none does.
    fn tell(&self, said: Said) -> Option<Said> {
        match &*lock(&self.hears) {
            Some(hears) => hears.send(said).err().map(|unheard| unheard.0),
            None => Some(said),
        }
    }

    /// The connection has ended, and whatever waits for the host with it.
    pub(super) fn end(&self) {
        lock(&self.asides).clear();
    }

    /// The surface lets go of the session from here on. What a command that still runs comes
    /// to is no news to it, so losing the connection is no failure of that command.
    pub(super) fn leaves(&self) {
        self.leaves.store(true, Ordering::Release);
    }

    /// Nobody holds the session any more, and the call of a command that is still running
    /// is not to keep the connection.
    pub(super) fn let_go(&self) {
        if let Some(calling) = lock(&self.calling).take() {
            calling.abort();
        }
    }
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Have the host stop the work behind an aside. It is asked at once, and its answer is of
/// no use.
fn close(client: &Client, aside_id: u64) {
    drop(client.call(CloseAside::new(aside_id)).now_or_never());
}

/// A command of the host, as the surface has it.
struct StandIn {
    session: Weak<RemoteSession>,
    slash: SlashState,
}

fn stand_in(session: &Weak<RemoteSession>, slash: SlashState) -> Arc<SlashCommandEntry> {
    let mut options = SlashCommandOptions::new();
    if let Some(kind) = &slash.doc.kind {
        options = options.with_kind(kind);
    }
    if let Some(topic) = slash.doc.topic {
        options = options.topic(topic);
    }
    let session = Weak::clone(session);
    let command = Arc::new(StandIn { session, slash });
    Arc::new(SlashCommandEntry::new(command, options))
}

#[async_trait]
impl SlashCommand for StandIn {
    fn name(&self) -> &str {
        &self.slash.doc.name
    }

    fn aliases(&self) -> Vec<&str> {
        let aliases = self.slash.doc.aliases.iter().map(String::as_str);
        aliases
            .filter(|alias| CommandSpec::is_valid_spelling(alias))
            .collect()
    }

    fn summary(&self) -> &str {
        &self.slash.doc.summary
    }

    fn activity(&self) -> CommandActivity {
        let said = &self.slash.activity;
        match said.is_proper() {
            true => said.clone(),
            false => CommandActivity::new("Waiting for the command"),
        }
    }

    fn usage(&self) -> &str {
        &self.slash.doc.usage
    }

    fn details(&self) -> &str {
        &self.slash.doc.details
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        self.slash.doc.subcommands.clone()
    }

    fn inputs(&self) -> Vec<String> {
        self.slash.doc.inputs.clone()
    }

    fn help_section(&self) -> Option<HelpSection> {
        self.slash.doc.section.clone()
    }

    fn cancellable(&self) -> bool {
        self.slash.cancellable
    }

    fn opens(&self) -> bool {
        self.slash.opens
    }

    fn echoed(&self) -> bool {
        self.slash.echoed
    }

    /// The host asks the command itself. One that it cannot ask offers nothing.
    async fn completions(
        &self,
        args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        let Some(session) = self.session.upgrade() else {
            return Vec::new();
        };
        let asked = Complete::arguments(self.name(), args);
        let offered = session.call(asked).await;
        offered.map(|offered| offered.rows).unwrap_or_default()
    }

    /// The host runs it against its own session, which is the one this stands in for.
    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let session = self.session.upgrade().ok_or_else(lost)?;
        let line = RunSlash::new(self.name(), args);
        let ran = run(&session, line, self.cancellable(), services).await;
        let left = session.slash.leaves.load(Ordering::Acquire) && session.client.is_lost();
        if left { Ok(()) } else { ran }
    }
}

/// The pages that are up while the command behind them goes on.
#[derive(Default)]
struct Pages(Mutex<HashMap<u64, OnScreen>>);

#[derive(Clone)]
struct OnScreen {
    page: Arc<dyn OpenPage>,
    /// Cancelled once the command is done with the page.
    left: CancellationToken,
}

impl Pages {
    fn get(&self, page_id: u64) -> Option<OnScreen> {
        lock(&self.0).get(&page_id).cloned()
    }

    /// Show `page` and give the host what the person does on it, until one of the two has
    /// closed it.
    async fn show(
        &self,
        session: &Arc<RemoteSession>,
        services: &dyn FrontendServices,
        page_id: u64,
        page: Page,
    ) {
        let up = match services.open_page(page).await {
            Ok(page) => OnScreen {
                page: Arc::from(page),
                left: CancellationToken::new(),
            },
            // The command hears that nobody looks at the page, so the reason is said here.
            Err(error) => {
                let hint = "use a surface that shows pages, such as the terminal's";
                return services.warn(&Warning::new(error.message(), hint));
            }
        };
        lock(&self.0).insert(page_id, up.clone());
        let acts = async {
            while let Some(act) = up.page.next().await {
                // It is answered once the command has done it.
                if session
                    .client
                    .call(ActOnPage::new(page_id, act))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        };
        up.left.run_until_cancelled(acts).await;
        lock(&self.0).remove(&page_id);
    }

    /// What the person answers, or nothing when the page is gone.
    async fn ask(&self, page_id: u64, question: PageQuestion) -> Option<PageAnswer> {
        let up = self.get(page_id)?;
        up.left
            .run_until_cancelled(up.page.ask(question))
            .await
            .flatten()
    }

    fn change(&self, session: &Arc<RemoteSession>, change: ChangePage) {
        let Some(up) = self.get(change.page_id) else {
            return;
        };
        match change.content {
            Some(content) => {
                let page = page_of(session, change.page_id, change.title, content);
                up.page.show(page);
            }
            None => up.left.cancel(),
        }
    }
}

/// Run `line` in the host, and do to the surface behind `services` what it asks for.
///
/// Dropping this cancels the command, if it can be cancelled.
async fn run(
    session: &Arc<RemoteSession>,
    line: RunSlash,
    cancellable: bool,
    services: &dyn FrontendServices,
) -> Result<()> {
    let slash = &session.slash;
    let turn = Arc::clone(&slash.turn).lock_owned().await;
    let (hears, mut said) = mpsc::unbounded_channel();
    *lock(&slash.hears) = Some(hears);
    let heard = Heard(slash);
    let pages = Pages::default();
    let mut ended = pin!(call(session, line, cancellable, turn));
    // The person has to answer the first, and the second are over when the surface has
    // nothing more to do for them. Neither holds up what else is said.
    let (mut asked, mut floated) = (FuturesUnordered::new(), FuturesUnordered::new());
    let ended = loop {
        tokio::select! {
            // What came before the answer is served before it.
            biased;
            Some(said) = said.recv() => serve(session, services, &pages, said, &mut asked, &mut floated),
            Some(()) = asked.next(), if !asked.is_empty() => {}
            Some(()) = floated.next(), if !floated.is_empty() => {}
            ended = &mut ended => break ended,
        }
    };
    drop(heard);
    while let Ok(said) = said.try_recv() {
        serve(session, services, &pages, said, &mut asked, &mut floated);
    }
    // The command is over without an answer to these.
    drop(asked);
    lock(&pages.0).clear();
    let ended = ended?;
    while floated.next().await.is_some() {}
    match ended.outcome {
        SlashOutcome::Done => {
            if ended.done {
                services.done();
            }
            Ok(())
        }
        _ => Err(Error::Other("the command was cancelled".to_owned())),
    }
}

/// For as long as this is held, a command hears what the host says.
struct Heard<'a>(&'a Slash);

impl Drop for Heard<'_> {
    fn drop(&mut self) {
        lock(&self.0.hears).take();
    }
}

/// Call the host with `line`, and return once what it said before its answer was taken.
///
/// The call goes on when this is dropped, and holds `turn` until the host has answered: a
/// host refuses the next command until then.
async fn call(
    session: &RemoteSession,
    line: RunSlash,
    cancellable: bool,
    turn: OwnedMutexGuard<()>,
) -> Result<SlashEnded> {
    let client = session.client.clone();
    let mut seen = session.seen.subscribe();
    let (mut tell, ended) = oneshot::channel();
    let calling = tokio::spawn(async move {
        let _turn = turn;
        let mut running = pin!(async {
            let (place, ended) = client.call_in_place(line).await?;
            let _ = seen.wait_for(|seen| seen.over || seen.taken >= place).await;
            Ok(ended)
        });
        tokio::select! {
            biased;
            ended = &mut running => {
                let _ = tell.send(ended);
                return;
            }
            () = tell.closed() => {}
        }
        let cancel = async {
            // It overtakes what is still on its way to the host, and is refused when the
            // command itself is.
            while cancellable && client.call(CancelSlash::default()).await.is_err() {
                tokio::time::sleep(AGAIN).await;
            }
            std::future::pending::<()>().await;
        };
        tokio::select! {
            _ = running => {}
            () = cancel => {}
        }
    });
    *lock(&session.slash.calling) = Some(calling.abort_handle());
    ended.await.map_err(|_| lost())?
}

/// Do what the host asks of the surface. What the person has to answer goes on in `asked`,
/// and a reply that is shown apart in `floated`.
fn serve<'a>(
    session: &'a Arc<RemoteSession>,
    services: &'a dyn FrontendServices,
    pages: &'a Pages,
    said: Said,
    asked: &mut FuturesUnordered<BoxFuture<'a, ()>>,
    floated: &mut FuturesUnordered<BoxFuture<'a, ()>>,
) {
    let said = match said {
        Said::Host(said) => *said,
        Said::Aside(aside, answered) => {
            let open = Open {
                session: Arc::downgrade(session),
                aside_id: aside.aside_id,
            };
            let reply = async move {
                let _open = open;
                answered.await.map_err(|_| lost())?
            };
            // The host has gone on already, so there is nobody to tell of an error.
            let floats = async move { drop(services.aside(&aside.title, reply.boxed()).await) };
            return begin(floats.boxed(), floated);
        }
    };
    let asks: BoxFuture<'a, ()> = match said {
        HostSaid::Print(Print { text, notice, .. }) => {
            return match notice {
                Some(kind) => services.notice(kind, &text),
                None => services.print(&text),
            };
        }
        HostSaid::Progress(progress) => {
            return services.progress(progress.notice, &progress.text);
        }
        HostSaid::Warn(warned) => {
            return services.warn(&Warning::new(warned.message, warned.hint));
        }
        // The host has said that it takes turns, so there is nobody to tell that this
        // surface does not.
        HostSaid::Submit(turn) => {
            let sent = match turn.line {
                Some(line) => services.submit_as(turn.text, line),
                None => services.submit(turn.text),
            };
            return drop(sent);
        }
        HostSaid::Fill(fill) => {
            let filled = match fill.pasted {
                true => services.paste_prompt(&fill.text),
                false => services.fill_prompt(&fill.text),
            };
            if let Err(error) = filled {
                services.warn(&Warning::new(
                    crate::permissions::plain_error(&error),
                    format!("type {} yourself", fill.text.trim_end()),
                ));
            }
            return;
        }
        HostSaid::Ask(ask, answering) => async move {
            match services.ask(&ask.question).await {
                Ok(answer) => answering.answer(&AskResult::new(answer)),
                Err(error) => answering.refuse(&error),
            }
        }
        .boxed(),
        HostSaid::Pick(pick, answering) => async move {
            match services.pick(&pick.title, pick.items).await {
                Ok(row) => answering.answer(&PickResult::new(row)),
                Err(error) => answering.refuse(&error),
            }
        }
        .boxed(),
        HostSaid::PickModel(asked, answering) => async move {
            match services.pick_model(asked.offers).await {
                Ok(pick) => answering.answer(&ModelPicked::new(pick)),
                Err(error) => answering.refuse(&error),
            }
        }
        .boxed(),
        HostSaid::SetUpProvider(_, answering) => async move {
            match services.add_provider().await {
                Ok(name) => answering.answer(&ProviderChosen::new(name)),
                Err(error) => answering.refuse(&error),
            }
        }
        .boxed(),
        HostSaid::FillIn(asked, answering) => async move {
            match services.fill_in(asked.form).await {
                Ok(filled) => answering.answer(&filled),
                Err(error) => answering.refuse(&error),
            }
        }
        .boxed(),
        HostSaid::ShowAgent(shown, answering) => async move {
            match services.show_agent(&shown.agent).await {
                Ok(()) => answering.answer(&EmptyResult::new()),
                Err(error) => answering.refuse(&error),
            }
        }
        .boxed(),
        HostSaid::Page(shown, answering) if shown.open => {
            let page_id = shown.page_id;
            let page = page_of(session, page_id, shown.title, shown.content);
            async move {
                pages.show(session, services, page_id, page).await;
                answering.answer(&EmptyResult::new());
            }
            .boxed()
        }
        HostSaid::AskOnPage(asked, answering) => {
            let question = question_of(session, *asked);
            async move {
                let (page_id, question) = question;
                let answer = pages.ask(page_id, question).await;
                answering.answer(&PageAnswered::new(answer));
            }
            .boxed()
        }
        HostSaid::ChangePage(change) => return pages.change(session, change),
        HostSaid::SayOnPage(said) => {
            if let Some(up) = pages.get(said.page_id) {
                up.page.say(&said.text);
            }
            return;
        }
        HostSaid::Page(shown, answering) => {
            let page = page_of(session, shown.page_id, shown.title, shown.content);
            async move {
                match services.page(page).await {
                    Ok(()) => answering.answer(&EmptyResult::new()),
                    Err(error) => answering.refuse(&error),
                }
            }
            .boxed()
        }
        HostSaid::Switch(to, answering) => async move {
            match services.switch_to(to).await {
                Ok(switched) => answering.answer(&switched),
                Err(error) => answering.refuse(&error),
            }
        }
        .boxed(),
        _ => return,
    };
    begin(asks, asked);
}

/// Start `work` before anything else is served, and keep it if it has to wait.
fn begin<'a>(mut work: BoxFuture<'a, ()>, waits: &mut FuturesUnordered<BoxFuture<'a, ()>>) {
    if work.as_mut().now_or_never().is_none() {
        waits.push(work);
    }
}

/// An aside on the surface. When it goes without an answer, the work behind it does too.
struct Open {
    session: Weak<RemoteSession>,
    aside_id: u64,
}

impl Drop for Open {
    fn drop(&mut self) {
        let Some(session) = self.session.upgrade() else {
            return;
        };
        let unanswered = lock(&session.slash.asides).remove(&self.aside_id).is_some();
        if unanswered {
            close(&session.client, self.aside_id);
        }
    }
}

/// A page of this surface, whose rows ask the host what is behind them.
fn page_of(
    session: &Arc<RemoteSession>,
    page_id: u64,
    title: String,
    content: ShownContent,
) -> Page {
    let (columns, rows) = match content {
        ShownContent::Text { text } => return Page::text(title, text),
        ShownContent::Parts { parts } => return Page::parts(title, parts),
        ShownContent::Table { columns, rows } => (columns, rows),
        ShownContent::Browser { browser } => {
            let source = Behind {
                session: Arc::downgrade(session),
                on: Handle::current(),
                page_id,
            };
            return Page::browser(title, browser, source);
        }
        ShownContent::Diagram { diagram } => return Page::diagram(title, diagram),
        ShownContent::Review { review } => return Page::review(title, *review),
        _ => return Page::text(title, ""),
    };
    let rows = rows.into_iter().enumerate().map(|(at, row)| {
        let has_detail = row.has_detail;
        let row = PageRow::new(row.cells);
        if !has_detail {
            return row;
        }
        let (session, on) = (Arc::downgrade(session), Handle::current());
        let asked = ReadDetail::new(page_id, at);
        row.with_detail_lazy(move || match ask(&session, &on, asked) {
            Ok(detail) => detail.text,
            Err(error) => unread(&error),
        })
    });
    Page::table(title, columns, rows.collect())
}

/// The question of `asked` and the page it is on. What is typed in answer is shown to the
/// host when the command has something to say of it.
fn question_of(session: &Arc<RemoteSession>, asked: AskOnPage) -> (u64, PageQuestion) {
    let page_id = asked.page_id;
    let mut question = asked.question;
    if let Some(field) = question.field.as_mut().filter(|_| asked.previews) {
        let (session, on) = (Arc::downgrade(session), Handle::current());
        let preview = move |text: &str| {
            let asked = PreviewAnswer::new(page_id, text);
            match ask(&session, &on, asked) {
                Ok(said) => said.parts,
                Err(error) => vec![PagePart::note(format!(
                    "This could not be read: {}",
                    error.message()
                ))],
            }
        };
        field.preview = Some(PagePreview::new(preview));
    }
    (page_id, question)
}

/// What the host has behind the rows of a browser.
struct Behind {
    session: Weak<RemoteSession>,
    on: Handle,
    page_id: u64,
}

impl BrowserSource for Behind {
    fn read(&self, row: usize, sheet: Sheet) -> Vec<PagePart> {
        let asked = ReadDetail::new(self.page_id, row).with_sheet(Some(sheet));
        match ask(&self.session, &self.on, asked) {
            Ok(detail) => detail.parts,
            Err(error) => vec![PagePart::note(unread(&error))],
        }
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let asked = FindInPage::new(self.page_id, text);
        // Nothing found is what a search that failed can say. The page still works, and
        // whatever is wrong with the host is said when a row is read.
        ask(&self.session, &self.on, asked).map_or_else(|_| Vec::new(), |found| found.rows)
    }
}

fn unread(error: &Error) -> String {
    format!("This row could not be read: {}", error.message())
}

/// What the host answers. This waits for it, so it is not for a thread that has anything
/// else to do.
fn ask<C>(session: &Weak<RemoteSession>, on: &Handle, asked: C) -> Result<C::Reply>
where
    C: Call + Send + Sync + 'static,
    C::Reply: Send + 'static,
{
    let session = Weak::clone(session);
    let (tell, told) = std::sync::mpsc::channel();
    on.spawn(async move {
        let read = match session.upgrade() {
            Some(session) => session.client.call(asked).await,
            None => Err(lost()),
        };
        let _ = tell.send(read);
    });
    told.recv().unwrap_or_else(|_| Err(lost()))
}
