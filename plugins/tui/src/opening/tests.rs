use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use futures::StreamExt;
use servo_agent_plugin_sdk::palette::Role;
use servo_agent_plugin_sdk::protocol::ExecOutcome;
use servo_agent_plugin_sdk::{
    CommandActivity, CommandLevel, CreateOpts, FrontendHost, ImportAdmin, ListFilter, Listing,
    NoticeKind, Page, PickItem, Placed, Presentation, PromptAdornmentEnv, PromptAdornmentSlot,
    PromptAdornmentSpan, ResumeOpts, SessionId, SessionMeta, SessionSurfaces, Sessions,
    SlashCommand, TurnId,
};
use tokio::sync::Notify;

use super::*;
use crate::agents::fake::FakeTree;
use crate::app::SETTLE;
use crate::commands::tests::{ThemeManager, meta};
use crate::frontend::tests::{Compacts, Fixed, Goes, Quiet, Unloadable, entry};
use crate::queue::fake::FakeQueue;
use crate::sessions::fake::{FakeLibrary, runs, saved};
use crate::terminal::Keyboard;

/// Something the host is asked for, which takes until the test says what it came to.
pub(crate) struct Step<T> {
    came: Mutex<Option<T>>,
    told: Notify,
    asked: AtomicUsize,
}

impl<T> Default for Step<T> {
    fn default() -> Self {
        Self {
            came: Mutex::default(),
            told: Notify::new(),
            asked: AtomicUsize::default(),
        }
    }
}

impl<T> Step<T> {
    pub(crate) fn comes_to(&self, value: T) {
        *self.came.lock().expect("not poisoned") = Some(value);
        self.told.notify_one();
    }

    pub(crate) fn asked(&self) -> bool {
        self.asked.load(Ordering::SeqCst) > 0
    }

    async fn ask(&self) -> T {
        self.asked.fetch_add(1, Ordering::SeqCst);
        loop {
            if let Some(value) = self.came.lock().expect("not poisoned").take() {
                return value;
            }
            self.told.notified().await;
        }
    }
}

/// A host that does nothing until it is told to, with one session to open.
#[derive(Default)]
pub(crate) struct Host {
    startup: Step<Result<StartupStep>>,
    answered: Step<Result<StartupAnswer>>,
    /// Whether the person agreed, each time they were asked.
    agreed: Mutex<Vec<bool>>,
    pub(crate) open: Step<Result<()>>,
    /// Why the next session asked about has no place to go, when it has none.
    unplaced: Mutex<Option<Error>>,
    session: OnceLock<Arc<FakeTree>>,
    closed: Mutex<Vec<(SessionId, EndReason)>>,
    /// What it was told of each session a surface left, which it does not end.
    left: Mutex<Vec<EndReason>>,
    /// The surface, and how many frames it had drawn when it asked for the project.
    shared: OnceLock<std::sync::Weak<Shared>>,
    frames: OnceLock<usize>,
    /// What the session says it has, when it can say.
    commands: Mutex<Option<Vec<Arc<SlashCommandEntry>>>>,
    /// The sessions it has stored.
    pub(crate) stored: Mutex<Vec<SessionMeta>>,
    /// The session the next one opened is, when it is not the one it has.
    pub(crate) other: Mutex<Option<Arc<FakeTree>>>,
    /// The agent that was asked for, when the next session opened is the one it runs in.
    agent: Mutex<Option<SessionId>>,
    adornments: Mutex<Option<Vec<Arc<dyn PromptAdornment>>>>,
    statuses: Mutex<Option<Vec<Arc<dyn StatusContribution>>>>,
    /// What closing a session comes to, when it takes until the test says so.
    pub(crate) closes: Mutex<Option<Arc<Step<Result<()>>>>>,
    /// What the project of a session elsewhere comes to; there is nothing to settle without
    /// one. And the folders it was asked about.
    elsewhere: Mutex<Option<StartupStep>>,
    settled_in: Mutex<Vec<std::path::PathBuf>>,
    resumed: Mutex<Vec<ResumeOpts>>,
}

impl Host {
    pub(crate) fn session(&self) -> &Arc<FakeTree> {
        self.session.get_or_init(|| FakeTree::of([]))
    }

    pub(crate) fn took(&self) -> Vec<String> {
        self.session().took.lock().expect("not poisoned").clone()
    }

    pub(crate) fn left(&self) -> Vec<EndReason> {
        self.left.lock().expect("not poisoned").clone()
    }

    pub(crate) fn closed(&self) -> Vec<EndReason> {
        let closed = self.closed.lock().expect("not poisoned");
        closed.iter().map(|(_, reason)| *reason).collect()
    }

    /// The project is settled as `answer`, without anything to ask.
    fn settles(&self, answer: StartupAnswer) {
        self.startup.comes_to(Ok(StartupStep::ready(answer)));
    }

    /// The project is settled and the session opens.
    pub(crate) fn goes_on(&self) {
        self.settles(StartupAnswer::proceed());
        self.open.comes_to(Ok(()));
    }

    async fn opened(&self) -> Result<Opened> {
        self.open.ask().await?;
        let other = self.other.lock().expect("not poisoned").take();
        let session = other.unwrap_or_else(|| Arc::clone(self.session()));
        let agent = self.agent.lock().expect("not poisoned").take();
        Ok(Opened::new(session as Arc<dyn SessionHandle>).with_agent(agent))
    }
}

#[async_trait]
impl Sessions for Host {
    async fn create(&self, _opts: CreateOpts) -> Result<Opened> {
        self.opened().await
    }

    async fn resume(&self, opts: ResumeOpts) -> Result<Opened> {
        self.resumed.lock().expect("not poisoned").push(opts);
        self.opened().await
    }

    async fn list(&self, _filter: ListFilter) -> Result<Listing> {
        let mut listing = Listing::default();
        listing.entries = self.stored.lock().expect("not poisoned").clone();
        Ok(listing)
    }

    async fn close(&self, session: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()> {
        self.closed
            .lock()
            .expect("not poisoned")
            .push((session.id(), reason));
        let closes = self.closes.lock().expect("not poisoned").take();
        match closes {
            Some(closes) => closes.ask().await,
            None => Ok(()),
        }
    }

    async fn leave(&self, _session: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()> {
        self.left.lock().expect("not poisoned").push(reason);
        Ok(())
    }

    async fn fork(
        &self,
        _opts: servo_agent_plugin_sdk::ForkOpts,
    ) -> Result<servo_agent_plugin_sdk::Forked> {
        Err(Error::Invalid("this manager cannot fork".to_owned()))
    }
}

#[async_trait]
impl SessionControl for Host {
    async fn startup(&self) -> Result<StartupStep> {
        let shared = self.shared.get().and_then(std::sync::Weak::upgrade);
        let _ = self
            .frames
            .set(shared.map_or(0, |shared| shared.drawn().len()));
        self.startup.ask().await
    }

    async fn startup_in(&self, dir: &std::path::Path) -> Result<StartupStep> {
        let mut settled = self.settled_in.lock().expect("not poisoned");
        settled.push(dir.to_path_buf());
        let step = self.elsewhere.lock().expect("not poisoned").take();
        Ok(step.unwrap_or(StartupStep::ready(StartupAnswer::proceed())))
    }

    async fn answer_startup(&self, accept: bool) -> Result<StartupAnswer> {
        self.agreed.lock().expect("not poisoned").push(accept);
        self.answered.ask().await
    }

    async fn before_first_send(&self, _: &Arc<dyn SessionHandle>) -> Result<Placed> {
        match self.unplaced.lock().expect("not poisoned").take() {
            Some(why) => Err(why),
            None => Ok(Placed::Kept { note: None }),
        }
    }
}

impl SessionSurfaces for Host {
    fn presentation(&self, _cwd: &std::path::Path) -> Presentation {
        Presentation::default()
    }

    fn slash_commands(&self, _: &Arc<dyn SessionHandle>) -> Option<Vec<Arc<SlashCommandEntry>>> {
        self.commands.lock().expect("not poisoned").clone()
    }

    fn prompt_adornments(
        &self,
        _: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<dyn PromptAdornment>>> {
        self.adornments.lock().expect("not poisoned").clone()
    }

    fn statuses(&self, _: &Arc<dyn SessionHandle>) -> Option<Vec<Arc<dyn StatusContribution>>> {
        self.statuses.lock().expect("not poisoned").clone()
    }
}

/// A surface somebody is sitting at, on a host that has done nothing yet.
pub(crate) struct Desk {
    pub(crate) host: Arc<Host>,
    pub(crate) shared: Arc<Shared>,
    typed: mpsc::UnboundedSender<io::Result<Input>>,
    pub(crate) signals: Arc<Signals>,
    pub(crate) running: JoinHandle<Result<u8>>,
}

impl Desk {
    pub(crate) fn new() -> Self {
        Self::with(FrontendStart::default())
    }

    fn with(start: FrontendStart) -> Self {
        Self::on(start, None, None, None)
    }

    /// The same on a host that can set providers up.
    pub(crate) fn over(start: FrontendStart, providers: Option<Arc<dyn ProviderAdmin>>) -> Self {
        Self::on(start, None, providers, None)
    }

    /// A desk whose host has `library`, can set `providers` up, and has `imports` to bring.
    pub(crate) fn on(
        start: FrontendStart,
        library: Option<Arc<FakeLibrary>>,
        providers: Option<Arc<dyn ProviderAdmin>>,
        imports: Option<Arc<dyn ImportAdmin>>,
    ) -> Self {
        let host = Arc::new(Host::default());
        let (typed, mut keys) = mpsc::unbounded_channel();
        let mut app = blank(&start, Keymap::default(), History::at(None));
        if !app.cwd.is_empty() {
            app.cwd = "~/project".to_owned();
        }
        let signals = Arc::new(Signals::none());
        let mut offers = FrontendHost::new(Arc::clone(&host) as Arc<dyn Sessions>)
            .with_control(Arc::clone(&host) as Arc<dyn SessionControl>)
            .with_config(Arc::new(ThemeManager::new()));
        if let Some(library) = library {
            offers = offers.with_library(library);
        }
        if let Some(providers) = &providers {
            offers = offers.with_providers(Arc::clone(providers));
        }
        if let Some(imports) = imports {
            offers = offers.with_imports(imports);
        }
        let shared = Arc::new(Shared::detached_with(app, offers));
        let keys = futures::stream::poll_fn(move |cx| keys.poll_recv(cx)).boxed();
        shared.read_with(Keyboard::reading(Some(keys)));
        let _ = host.shared.set(Arc::downgrade(&shared));
        let caps = Capabilities {
            sessions: Arc::clone(&host) as Arc<dyn Sessions>,
            control: Some(Arc::clone(&host) as Arc<dyn SessionControl>),
            surfaces: Some(Arc::clone(&host) as Arc<dyn SessionSurfaces>),
            providers,
        };
        let running = tokio::spawn(crate::frontend::show(
            Arc::clone(&shared),
            caps,
            start,
            Vec::new(),
            Arc::clone(&signals),
        ));
        Self {
            host,
            shared,
            typed,
            signals,
            running,
        }
    }

    pub(crate) fn press(&self, code: KeyCode, held: KeyModifiers) {
        let key = Input::Key(KeyEvent::new(code, held));
        self.typed.send(Ok(key)).expect("the surface reads keys");
    }

    pub(crate) fn writes(&self, text: &str) {
        for c in text.chars() {
            self.press(KeyCode::Char(c), KeyModifiers::NONE);
        }
    }

    pub(crate) fn pastes(&self, text: &str) {
        let paste = Input::Paste(text.to_owned());
        self.typed.send(Ok(paste)).expect("the surface reads keys");
    }

    /// Type `text` and send it.
    pub(crate) fn sends(&self, text: &str) {
        self.writes(text);
        self.press(KeyCode::Enter, KeyModifiers::NONE);
    }

    /// The last frame.
    pub(crate) fn screen(&self) -> String {
        self.shared.drawn().pop().unwrap_or_default()
    }

    /// Wait until `done`, which `what` names.
    pub(crate) async fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
        for _ in 0..4000 {
            if done(self) {
                return;
            }
            a_millisecond().await;
        }
        panic!("never {what}; the screen:\n{}", self.screen());
    }

    pub(crate) async fn shows(&self, text: &str) {
        self.until(text, |desk| desk.screen().contains(text)).await;
    }

    /// The session is up in place of the opening.
    pub(crate) async fn ready(&self) {
        self.until("ready", |desk| desk.shared.is_attached()).await;
    }

    pub(crate) async fn draft_is(&self, text: &str) {
        self.until(text, |desk| desk.shared.app().input.text() == text)
            .await;
    }

    pub(crate) async fn ends(self) -> Result<u8> {
        tokio::time::timeout(Duration::from_secs(60), self.running)
            .await
            .expect("the surface ends")
            .expect("it does not panic")
    }
}

fn question() -> StartupStep {
    StartupStep::Ask(StartupQuestion::new(
        "~/project brings its own config",
        "Trust this project?",
        vec!["Trust it".to_owned(), "Quit".to_owned()],
    ))
}

/// The person sees the surface whatever the project costs, and it says only what is
/// certain: their theme, the prompt, and the directory.
#[tokio::test(start_paused = true)]
async fn the_first_frame_does_not_wait_for_the_project() {
    let desk = Desk::new();
    desk.until("asked for the project", |desk| desk.host.startup.asked())
        .await;
    assert!(
        desk.host.frames.get().is_some_and(|frames| *frames > 0),
        "the project is asked for once there is a frame"
    );
    insta::assert_snapshot!(desk.shared.drawn()[0]);
    assert!(!desk.host.open.asked());
}

/// A session that is brought back says where it runs, and until it does the directory
/// `servo` was typed in would be a guess.
#[tokio::test(start_paused = true)]
async fn the_directory_is_blank_until_a_resumed_session_says_it() {
    let start =
        FrontendStart::default().with_resume(Some(servo_agent_plugin_sdk::ResumeTarget::Latest));
    let desk = Desk::with(start);
    desk.until("drawn", |desk| !desk.screen().is_empty()).await;
    assert_eq!(desk.shared.app().cwd, "");
    assert_eq!(desk.shared.app().branch, None);

    desk.host.goes_on();
    desk.ready().await;
    assert_ne!(desk.shared.app().cwd, "");
}

/// The log says what was sent and not what still waits, so the session is asked for that.
#[tokio::test(start_paused = true)]
async fn what_waits_in_a_session_is_in_the_dock_once_it_is_open() {
    let holds = |session: &FakeTree, unsent: &str, queued: &str| {
        let mut queue = FakeQueue::default();
        queue.left(unsent.into());
        queue.waits(queued.into(), TurnId::new("t2"));
        *session.queue.lock().expect("not poisoned") = Some(queue);
    };
    let desk = Desk::new();
    desk.shared.replace_slash_commands(Vec::new());
    let session = desk.host.session();
    holds(session, "left over", "theirs");
    session.turn.send_replace(true);
    desk.host.goes_on();
    desk.ready().await;
    desk.shows("theirs").await;
    desk.shows("Not sent: left over").await;
    assert!(desk.shared.app().status.busy());

    // The same for one that is opened in its place.
    session.turn.send_replace(false);
    desk.until("at rest", |desk| !desk.shared.app().status.busy())
        .await;
    let other = FakeTree::of([]);
    holds(&other, "left there", "another");
    *desk.host.other.lock().expect("not poisoned") = Some(other);
    desk.host.open.comes_to(Ok(()));
    desk.sends("/new");
    desk.shows("another").await;
    desk.shows("Not sent: left there").await;
    assert!(!desk.screen().contains("theirs"));
}

/// Nothing sends one but the person, so the surface is at rest with it and leaves without a
/// question.
#[tokio::test(start_paused = true)]
async fn what_was_not_sent_is_no_work_to_ask_about_on_leaving() {
    let desk = Desk::new();
    desk.shared.replace_slash_commands(Vec::new());
    let mut queue = FakeQueue::default();
    queue.left("left over".into());
    *desk.host.session().queue.lock().expect("not poisoned") = Some(queue);
    desk.host.goes_on();
    desk.ready().await;
    desk.shows("Not sent: left over").await;
    assert!(!desk.shared.app().status.busy());
    desk.sends("/quit");
    assert_eq!(desk.ends().await.expect("it leaves"), 0);
}

/// The values come in without moving anything that was on the screen.
#[tokio::test(start_paused = true)]
async fn the_model_and_effort_are_blank_until_the_session_has_them() {
    let start = FrontendStart::default().with_model(Some("acme/fast".to_owned()));
    let desk = Desk::with(start);
    desk.writes("hello");
    desk.shows("hello").await;
    let before = desk.screen();
    assert!(!before.contains("fast"), "{before}");
    assert_eq!(desk.shared.app().effort, None);

    desk.host.goes_on();
    desk.shows("fast").await;
    let after = desk.screen();
    let row = |screen: &str, text: &str| screen.lines().position(|line| line.contains(text));
    assert_eq!(row(&before, "hello"), row(&after, "hello"));
    let last = |screen: &str| screen.lines().last().map(str::trim).map(str::to_owned);
    let (blank, known) = (last(&before).expect("a row"), last(&after).expect("a row"));
    assert!(
        known.ends_with(&blank),
        "{known:?} says more than {blank:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn what_is_typed_while_the_project_is_settled_is_shown_and_kept() {
    let desk = Desk::new();
    desk.writes("fix the par");
    desk.shows("fix the par").await;
    assert!(!desk.host.open.asked(), "nothing was waited for");

    desk.host.goes_on();
    desk.ready().await;
    desk.writes("ser");
    desk.draft_is("fix the parser").await;
    assert!(desk.host.took().is_empty(), "nobody sent it");
}

/// Sent once each and in the order they were typed, whatever was waited for.
#[tokio::test(start_paused = true)]
async fn lines_sent_early_go_to_the_session_in_order() {
    let desk = Desk::new();
    desk.sends("first");
    desk.sends("second");
    desk.writes("third");
    desk.draft_is("third").await;
    desk.shows("second").await;
    let screen = desk.screen();
    assert!(screen.contains("first"), "it waits in the dock:\n{screen}");
    assert!(desk.host.took().is_empty());

    desk.host.settles(StartupAnswer::proceed());
    desk.until("asked for the session", |desk| desk.host.open.asked())
        .await;
    assert!(desk.host.took().is_empty(), "there is no session yet");
    desk.host.open.comes_to(Ok(()));
    desk.until("sent", |desk| !desk.host.took().is_empty())
        .await;
    desk.host.session().turn.send_replace(false);
    desk.until("sent both", |desk| {
        desk.host.took().len() + desk.shared.app().queue.queued().len() > 1
    })
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(desk.host.took(), ["first", "second"]);
    assert_eq!(
        desk.shared.app().input.text(),
        "third",
        "the draft is still a draft"
    );
}

/// The mode is not on screen yet, so a press that was remembered could loosen one the
/// person never saw. It is said to come later, and what was sent goes on under the mode
/// the session has.
#[tokio::test(start_paused = true)]
async fn the_mode_key_says_that_the_mode_can_be_changed_once_the_session_is_open() {
    let desk = Desk::new();
    desk.sends("fix it");
    desk.press(KeyCode::Char('p'), KeyModifiers::CONTROL);
    desk.shows("The session is not open yet").await;
    desk.shows("wait for the session to open, then change the permission mode")
        .await;

    desk.host.goes_on();
    desk.until("sent", |desk| !desk.host.took().is_empty())
        .await;
    settled().await;
    assert_eq!(desk.host.took(), ["fix it"]);
    // This session takes no mode, so a press kept for it would be refused out loud.
    let screen = desk.screen();
    assert!(!screen.contains("could not be changed"), "{screen}");
}

/// The question has every key while it is up, and a mode is no answer to it.
#[tokio::test(start_paused = true)]
async fn the_mode_key_is_no_answer_to_the_startup_question() {
    let desk = Desk::new();
    desk.host.startup.comes_to(Ok(question()));
    desk.shows("Trust this project?").await;
    desk.shared.app().read_the_startup_question();
    desk.press(KeyCode::Char('p'), KeyModifiers::CONTROL);
    settled().await;
    assert!(desk.shared.app().blocks.is_empty());
    assert!(!desk.host.answered.asked());
}

/// What a slash means is the session's to say, so a line is looked at for names once there
/// is one.
#[tokio::test(start_paused = true)]
async fn a_held_line_names_its_files_to_the_session_and_pasted_text_stays_text() {
    let desk = Desk::new();
    desk.sends("read @a.txt");
    desk.typed
        .send(Ok(Input::Paste("/x".to_owned())))
        .expect("the surface reads keys");
    desk.press(KeyCode::Enter, KeyModifiers::NONE);

    desk.host.goes_on();
    desk.until("sent", |desk| !desk.host.took().is_empty())
        .await;
    desk.host.session().turn.send_replace(false);
    desk.until("sent both", |desk| desk.host.took().len() == 2)
        .await;
    let took = desk.host.took();
    assert_eq!(took, ["read @a.txt", "/x"], "a pasted slash runs nothing");
    let session = desk.host.session();
    let named = session.named.lock().expect("not poisoned").clone();
    assert_eq!(named, ["@a.txt"]);
}

/// A command runs between turns: one that was held is not refused for the turn ahead of
/// it, it waits for it.
#[tokio::test(start_paused = true)]
async fn a_held_command_waits_for_the_turn_before_it() {
    let desk = Desk::new();
    desk.sends("fix it");
    desk.sends("!make");
    desk.host.goes_on();
    desk.until("sent", |desk| !desk.host.took().is_empty())
        .await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(desk.host.took(), ["fix it"], "the turn is running");
    assert!(
        desk.screen().contains("!make"),
        "and it still waits in the dock"
    );

    desk.host.session().turn.send_replace(false);
    desk.until("run", |desk| desk.host.took().len() == 2).await;
    assert_eq!(desk.host.took(), ["fix it", "!make"]);
}

/// `--prompt` is the first line of the session, so it waits for one as a typed line does.
#[tokio::test(start_paused = true)]
async fn the_prompt_of_the_command_line_is_sent_once_the_session_is_open() {
    let start = FrontendStart::default().with_prompt(Some("repair the parser".to_owned()));
    let desk = Desk::with(start);
    desk.until("drawn", |desk| !desk.screen().is_empty()).await;
    assert!(desk.host.took().is_empty(), "there is no session yet");

    desk.host.goes_on();
    desk.until("sent", |desk| !desk.host.took().is_empty())
        .await;
    assert_eq!(desk.host.took(), ["repair the parser"]);
}

/// The task the command line named is the first turn, and what was typed goes behind it.
#[tokio::test(start_paused = true)]
async fn the_task_of_the_command_line_goes_before_what_was_typed() {
    let start = FrontendStart::default().with_task(Some("the task".to_owned()));
    let desk = Desk::with(start);
    desk.sends("typed");
    desk.host.goes_on();
    desk.until("sent", |desk| !desk.host.took().is_empty())
        .await;
    desk.host.session().turn.send_replace(false);
    desk.until("sent both", |desk| desk.host.took().len() == 2)
        .await;
    assert_eq!(desk.host.took(), ["the task", "typed"]);
}

/// The task is the work ahead of the first line that waits, whoever sent it: a command
/// typed behind it runs once its turn has gone well and comes back when it has not.
#[tokio::test(start_paused = true)]
async fn what_waits_behind_the_task_goes_only_once_its_turn_completes() {
    for (reason, sent) in [
        (TurnReason::Completed, vec!["the task", "!make"]),
        (TurnReason::Interrupted, vec!["the task"]),
        (TurnReason::Error, vec!["the task"]),
    ] {
        let start = FrontendStart::default().with_task(Some("the task".to_owned()));
        let desk = Desk::with(start);
        desk.sends("!make");
        desk.host.goes_on();
        desk.until("sent", |desk| !desk.host.took().is_empty())
            .await;
        settled().await;
        assert_eq!(desk.host.took(), ["the task"], "the turn is running");

        desk.host.session().finish_turn(reason);
        settled().await;
        assert_eq!(desk.host.took(), sent, "{reason:?}");
        assert_eq!(desk.waiting(), 0, "{reason:?}");
        let back = desk.shared.app().input.text().to_owned();
        let kept = if sent.len() == 1 { "!make" } else { "" };
        assert_eq!(back, kept, "{reason:?}");
    }
}

/// The host says what to do about its own error, so it comes back as it was, and what
/// was sent goes nowhere.
#[tokio::test(start_paused = true)]
async fn a_project_that_cannot_be_settled_sends_nothing() {
    let desk = Desk::new();
    desk.sends("fix it");
    desk.shows("fix it").await;
    let broken = Error::Other("the config is not JSON".to_owned());
    desk.host.startup.comes_to(Err(broken.clone()));
    let host = Arc::clone(&desk.host);
    assert_eq!(desk.ends().await, Err(broken));
    assert!(host.took().is_empty() && !host.open.asked());
}

#[tokio::test(start_paused = true)]
async fn a_session_that_does_not_open_ends_the_surface_with_its_error() {
    let desk = Desk::new();
    desk.sends("fix it");
    desk.host.settles(StartupAnswer::proceed());
    let failed = Error::Other("no such session".to_owned());
    desk.host.open.comes_to(Err(failed.clone()));
    let host = Arc::clone(&desk.host);
    assert_eq!(desk.ends().await, Err(failed));
    assert!(host.took().is_empty() && host.closed().is_empty());
}

#[tokio::test(start_paused = true)]
async fn declining_the_project_sends_nothing_and_leaves() {
    let desk = Desk::new();
    desk.sends("fix it");
    desk.host.startup.comes_to(Ok(question()));
    desk.shows("Trust this project?").await;
    desk.press(KeyCode::Esc, KeyModifiers::NONE);
    desk.until("answered", |desk| desk.host.answered.asked())
        .await;
    assert_eq!(*desk.host.agreed.lock().expect("not poisoned"), [false]);
    desk.host.answered.comes_to(Ok(StartupAnswer::stop()));
    let host = Arc::clone(&desk.host);
    assert_eq!(desk.ends().await, Ok(0));
    assert!(host.took().is_empty() && !host.open.asked());
}

impl Desk {
    /// Send three lines and one that says nothing, and leave a fourth half typed, with a
    /// history that is a file. Answers the file, and the directory it is in.
    async fn waits_with_a_history(&self) -> (tempfile::TempDir, std::path::PathBuf) {
        let home = tempfile::tempdir().expect("a home");
        let file = home.path().join("history");
        std::fs::write(&file, "from before\n").expect("a history");
        self.shared.app().history = History::at(Some(file.clone()));
        for line in ["fix it", "!make", "!", "/new"] {
            self.sends(line);
        }
        self.writes("half");
        self.draft_is("half").await;
        (home, file)
    }
}

fn kept(file: &std::path::Path) -> Vec<String> {
    let kept = std::fs::read_to_string(file).expect("a history");
    kept.lines().map(str::to_owned).collect()
}

/// A start that comes to nothing takes the lines sent ahead of it off the screen, and
/// they are what the person wrote: Up finds them the next time, in the order they were
/// typed.
#[tokio::test(start_paused = true)]
async fn lines_sent_before_a_start_that_fails_or_is_declined_are_kept_to_recall() {
    let broken = || Error::Other("the config is not JSON".to_owned());
    for name in ["project", "answer", "session", "declined"] {
        let desk = Desk::new();
        let (_home, file) = desk.waits_with_a_history().await;
        match name {
            "project" => desk.host.startup.comes_to(Err(broken())),
            "session" => {
                desk.host.settles(StartupAnswer::proceed());
                desk.host.open.comes_to(Err(broken()));
            }
            _ => {
                desk.host.startup.comes_to(Ok(question()));
                desk.shows("Trust this project?").await;
                desk.press(KeyCode::Esc, KeyModifiers::NONE);
                desk.host.answered.comes_to(match name {
                    "answer" => Err(broken()),
                    _ => Ok(StartupAnswer::stop()),
                });
            }
        }
        let host = Arc::clone(&desk.host);
        assert_eq!(desk.ends().await.is_ok(), name == "declined", "{name}");
        assert!(host.took().is_empty(), "{name}");
        assert_eq!(
            kept(&file),
            ["from before", "fix it", "!make", "/new"],
            "{name}"
        );
    }
}

/// The first throws the draft away, as it does in a session, and says what the next does.
/// The host never answers here, so nothing else ends the start.
#[tokio::test(start_paused = true)]
async fn a_second_ctrl_c_leaves_a_start_that_does_not_end() {
    let desk = Desk::new();
    desk.shows("Checking project trust").await;
    desk.writes("hello");
    desk.draft_is("hello").await;

    desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
    desk.shows("Checking project trust, press Ctrl+C again to quit")
        .await;
    assert_eq!(desk.shared.app().input.text(), "");

    // Somebody who goes on writing did not ask to leave.
    desk.writes("more");
    desk.until("said no longer", |desk| !desk.screen().contains("again"))
        .await;
    desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
    desk.shows("press Ctrl+C again to quit").await;
    desk.press(
        KeyCode::Modifier(crossterm::event::ModifierKeyCode::LeftControl),
        KeyModifiers::CONTROL,
    );
    desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(desk.ends().await, Ok(0));
}

/// A draft that comes between, or anything else that takes the key, holds nobody.
#[tokio::test(start_paused = true)]
async fn a_second_ctrl_c_leaves_whatever_the_first_was_taken_for() {
    let desk = Desk::new();
    desk.shows("Checking project trust").await;
    desk.writes("one");
    desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
    desk.shows("press Ctrl+C again to quit").await;
    desk.pastes("two");
    desk.draft_is("two").await;
    desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(desk.ends().await, Ok(0));
}

/// Somebody who leaves on purpose has let go of what they had sent.
#[tokio::test(start_paused = true)]
async fn lines_sent_before_the_person_leaves_are_not_kept() {
    for name in ["ctrl-c", "/quit", "signal"] {
        let desk = Desk::new();
        let (_home, file) = desk.waits_with_a_history().await;
        match name {
            "signal" => desk.signals.raise(),
            "/quit" => {
                desk.shared.app().input.clear();
                desk.sends("/quit");
            }
            _ => {
                desk.shared.app().input.clear();
                desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
            }
        }
        assert!(desk.ends().await.is_ok(), "{name}");
        assert_eq!(kept(&file), ["from before"], "{name}");
    }
}

/// The question can come up in the middle of a sentence: the sentence goes on into the
/// draft, its `Enter` neither sends it nor answers, and all of it is there afterwards.
#[tokio::test(start_paused = true)]
async fn a_sentence_the_question_comes_up_in_is_in_the_prompt_after_the_answer() {
    let desk = Desk::new();
    desk.writes("fix the ");
    desk.draft_is("fix the ").await;
    desk.host.startup.comes_to(Ok(question()));
    desk.shows("Trust this project?").await;
    desk.sends("json parser");
    desk.press(KeyCode::Down, KeyModifiers::NONE);
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.draft_is("fix the json parser").await;
    assert!(!desk.host.answered.asked(), "nothing was granted");

    desk.shared.app().read_the_startup_question();
    desk.press(KeyCode::Down, KeyModifiers::NONE);
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.until("answered", |desk| desk.host.answered.asked())
        .await;
    assert_eq!(*desk.host.agreed.lock().expect("not poisoned"), [true]);
    desk.until("gone", |desk| {
        !desk.screen().contains("Trust this project?")
    })
    .await;
    desk.shows("fix the json parser").await;
    desk.writes("!");
    desk.draft_is("fix the json parser!").await;

    desk.host.answered.comes_to(Ok(StartupAnswer::proceed()));
    desk.host.open.comes_to(Ok(()));
    desk.ready().await;
    assert_eq!(desk.shared.app().input.text(), "fix the json parser!");
    assert!(desk.host.took().is_empty());
}

/// A start that is quick says nothing about it: words that flash by are only noise.
#[tokio::test(start_paused = true)]
async fn a_start_that_takes_long_says_what_it_waits_for() {
    let desk = Desk::new();
    desk.until("asked for the project", |desk| desk.host.startup.asked())
        .await;
    let began = tokio::time::Instant::now();
    desk.shows("Checking project trust").await;
    let waited = began.elapsed();
    assert!(waited > Duration::from_millis(150), "{waited:?}");
    assert!(waited < Duration::from_millis(300), "{waited:?}");
    assert!(!desk.shared.drawn()[0].contains("Checking"));

    desk.host.settles(StartupAnswer::proceed());
    desk.shows("Starting a new session").await;
    desk.host.open.comes_to(Ok(()));
    desk.until("ready and quiet", |desk| {
        desk.shared.is_attached() && !desk.screen().contains("Starting a new session")
    })
    .await;
}

/// The person is what it waits for while the question is up, and the wait after their
/// answer is one of its own.
#[tokio::test(start_paused = true)]
async fn nothing_is_said_of_waiting_while_the_question_is_up() {
    let desk = Desk::new();
    desk.shows("Checking project trust").await;
    desk.host.startup.comes_to(Ok(question()));
    desk.shows("Trust this project?").await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(!desk.screen().contains("Checking project trust"));

    desk.press(KeyCode::Esc, KeyModifiers::NONE);
    desk.until("answered", |desk| desk.host.answered.asked())
        .await;
    let answered = tokio::time::Instant::now();
    desk.shows("Checking project trust").await;
    let waited = answered.elapsed();
    assert!(waited > Duration::from_millis(150), "{waited:?}");
}

/// A slow load after the project is trusted is not named as the check was, or the answer
/// would seem to have been missed.
#[tokio::test(start_paused = true)]
async fn a_trusted_project_that_loads_slowly_is_said_to_be_loading() {
    let desk = Desk::new();
    desk.shows("Checking project trust").await;
    desk.host.startup.comes_to(Ok(question()));
    desk.shows("Trust this project?").await;
    let before = desk.shared.drawn().len();

    desk.shared.app().read_the_startup_question();
    desk.press(KeyCode::Down, KeyModifiers::NONE);
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.shows("Loading the project").await;
    assert_eq!(*desk.host.agreed.lock().expect("not poisoned"), [true]);

    desk.host.answered.comes_to(Ok(StartupAnswer::proceed()));
    desk.shows("Starting a new session").await;
    let drawn = desk.shared.drawn();
    assert!(
        !drawn[before..]
            .iter()
            .any(|screen| screen.contains("Checking"))
    );
}

/// What the project sets about how a session is shown, and what its plugins add, come
/// with the answer; what the session itself says it has goes over that.
#[tokio::test(start_paused = true)]
async fn what_the_project_brings_is_on_the_surface_of_the_session() {
    let desk = Desk::new();
    *desk.host.statuses.lock().expect("not poisoned") = Some(vec![Arc::new(Fixed("session"))]);
    desk.host.settles(
        StartupAnswer::proceed()
            .with_warnings(vec![Warning::new("the project says so", "fix it")])
            .with_statuses(Some(vec![Arc::new(Fixed("project"))]))
            .with_commands(Some(vec![entry(Quiet("project"))]))
            .with_presentation(Some(
                Presentation::default().with_commands(CommandLevel::Output),
            )),
    );
    desk.host.open.comes_to(Ok(()));
    desk.ready().await;
    assert_eq!(desk.shared.app().commands, CommandLevel::Output);
    assert!(
        desk.shared.find("project").is_some(),
        "the project's command"
    );
    desk.shows("session").await;
    desk.shows("the project says so").await;

    desk.shared
        .replace(App::new("b/model".to_owned(), History::at(None)));
    assert_eq!(
        desk.shared.app().commands,
        CommandLevel::Output,
        "and the next one"
    );
}

/// Vim editing is on from the first frame, and once the project is settled it is
/// what the config with the project's says.
#[tokio::test(start_paused = true)]
async fn vim_editing_is_on_before_the_session_and_after_it() {
    let vim =
        || Presentation::default().with_editing_mode(servo_agent_plugin_sdk::EditingMode::Vim);
    let desk = Desk::with(FrontendStart::default().with_presentation(vim()));
    desk.writes("one two");
    desk.press(KeyCode::Esc, KeyModifiers::NONE);
    desk.writes("diwx");
    desk.draft_is("one").await;
    desk.shows("NORMAL").await;
    desk.host
        .settles(StartupAnswer::proceed().with_presentation(Some(vim())));
    desk.host.open.comes_to(Ok(()));
    desk.ready().await;
    desk.writes("u");
    desk.draft_is("one ").await;
    desk.shows("NORMAL").await;
}

/// A prompt adornment that draws its own name.
struct Edge(&'static str);

impl PromptAdornment for Edge {
    fn id(&self) -> &str {
        self.0
    }

    fn slot(&self) -> PromptAdornmentSlot {
        PromptAdornmentSlot::AboveLeft
    }

    fn render(&self, _: &PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>> {
        Some(vec![PromptAdornmentSpan::new(self.0, Role::Dim)])
    }
}

/// An answer to the start that brings the commands and adornments of `from`.
fn brings(from: &'static str, edge: &'static str) -> StartupAnswer {
    StartupAnswer::proceed()
        .with_commands(Some(vec![entry(Quiet(from))]))
        .with_prompt_adornments(Some(vec![Arc::new(Edge(edge))]))
}

/// The session's own plugins are what its first frame must show, over what settling the
/// project came to.
#[tokio::test(start_paused = true)]
async fn the_sessions_own_commands_and_adornments_go_over_the_projects() {
    let desk = Desk::new();
    *desk.host.commands.lock().expect("not poisoned") = Some(vec![entry(Quiet("session"))]);
    *desk.host.adornments.lock().expect("not poisoned") =
        Some(vec![Arc::new(Edge("session-edge"))]);
    desk.host.settles(brings("project", "project-edge"));
    desk.host.open.comes_to(Ok(()));
    desk.ready().await;

    assert!(desk.shared.find("session").is_some());
    assert!(desk.shared.find("project").is_none());
    desk.shows("session-edge").await;
    assert!(!desk.screen().contains("project-edge"), "{}", desk.screen());
}

/// A host that cannot say what a session has leaves what settling the project came to.
#[tokio::test(start_paused = true)]
async fn a_session_that_cannot_say_keeps_what_the_project_brings() {
    let desk = Desk::new();
    desk.host.settles(brings("project", "project-edge"));
    desk.host.open.comes_to(Ok(()));
    desk.ready().await;

    assert!(desk.shared.find("project").is_some());
    desk.shows("project-edge").await;
}

/// With nothing from either, what the surface was started with stays.
#[tokio::test(start_paused = true)]
async fn what_was_installed_stays_when_nothing_replaces_it() {
    let desk = Desk::new();
    desk.shared
        .replace_slash_commands(vec![entry(Quiet("installed"))]);
    desk.shared
        .replace_prompt_adornments(vec![Arc::new(Edge("installed-edge"))]);
    desk.host.goes_on();
    desk.ready().await;

    assert!(desk.shared.find("installed").is_some());
    desk.shows("installed-edge").await;
}

/// The notice of one message that came back to the prompt, `why` it was not sent.
pub(crate) fn unsent(why: &str) -> String {
    format!("1 message was not sent because {why}; it is back in the prompt")
}

/// The notice of one command that Up recalls, `why` it was not run.
pub(crate) fn unrun(why: &str) -> String {
    format!("1 command was not run because {why}; Up brings it back from input history")
}

/// The lines are sent before there is a session, and the session's place cannot be made
/// when the first one is released.
async fn released_with_no_place(lines: &[&str]) -> Desk {
    let desk = Desk::new();
    *desk.host.unplaced.lock().expect("not poisoned") =
        Some(Error::Other("the worktree could not be made".to_owned()));
    for line in lines {
        desk.sends(line);
    }
    desk.host.goes_on();
    desk.shows("the worktree could not be made").await;
    desk
}

/// The field runs what it holds by its first character, so two lines that came back as one
/// after `!` would both run in the shell. The commands go to the history instead, one by
/// one, and the words to the field.
#[tokio::test(start_paused = true)]
async fn commands_that_come_back_go_to_the_history_and_words_to_the_prompt() {
    let desk = released_with_no_place(&["!echo one", "touch X"]).await;
    desk.draft_is("touch X").await;
    let why = "of the error above";
    assert_eq!(desk.notices(), [unsent(why), unrun(why)]);
    assert!(desk.host.took().is_empty(), "nothing ran and nothing went");

    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.until("sent", |desk| !desk.host.took().is_empty())
        .await;
    assert_eq!(desk.host.took(), ["touch X"], "as words to the model");

    desk.press(KeyCode::Up, KeyModifiers::NONE);
    desk.press(KeyCode::Up, KeyModifiers::NONE);
    desk.draft_is("!echo one").await;
}

/// One line with nothing else in the field cannot be run together with anything, so it
/// comes back as it was typed.
#[tokio::test(start_paused = true)]
async fn a_single_line_comes_back_as_it_was_typed() {
    let desk = released_with_no_place(&["!  echo one"]).await;
    desk.draft_is("!  echo one").await;
    assert_eq!(
        desk.notices(),
        ["1 command was not run because of the error above; it is back in the prompt"]
    );
}

const WARNED: &str = "two skills share a name";

/// A desk whose session opens with a warning, on `lines` sent before it did. The first of
/// them, if there is one, has gone, and its turn is running.
async fn warned(lines: &[&str]) -> Desk {
    let desk = Desk::new();
    desk.shared.replace_slash_commands(Vec::new());
    for line in lines {
        desk.sends(line);
    }
    let warning = Warning::new(WARNED, "rename one of them");
    desk.host
        .settles(StartupAnswer::proceed().with_warnings(vec![warning]));
    desk.host.open.comes_to(Ok(()));
    desk.ready().await;
    let sent = lines.len().min(1);
    desk.until("the first is sent", |desk| desk.host.took().len() == sent)
        .await;
    desk
}

impl Desk {
    fn still_warns(&self) -> bool {
        self.shared.app().blocks.iter().any(|block| {
            matches!(block, crate::app::Block::Warning { message, .. } if message == WARNED)
        })
    }
}

/// What is wrong with the start is read once the session is up, and by then a line sent
/// ahead of it has gone already. The person has not seen the warning, so it stays until
/// they send a line with it in front of them.
#[tokio::test(start_paused = true)]
async fn a_line_sent_early_leaves_the_startup_warnings_up() {
    let desk = warned(&["fix it", "then test it"]).await;
    settled().await;
    assert!(desk.still_warns());

    desk.host.session().finish_turn(TurnReason::Completed);
    desk.until("the second is sent", |desk| desk.host.took().len() == 2)
        .await;
    settled().await;
    assert!(desk.still_warns());
    desk.host.session().finish_turn(TurnReason::Completed);
    settled().await;
    assert!(desk.still_warns());

    desk.sends("and this");
    desk.until("theirs is sent", |desk| desk.host.took().len() == 3)
        .await;
    settled().await;
    assert!(!desk.still_warns());
}

#[tokio::test(start_paused = true)]
async fn the_first_line_of_all_takes_the_startup_warnings_down() {
    let desk = warned(&[]).await;
    settled().await;
    assert!(desk.still_warns());
    desk.sends("fix it");
    desk.until("sent", |desk| desk.host.took().len() == 1).await;
    settled().await;
    assert!(!desk.still_warns());
}

/// A line of the person's own can join the turn that the early one started.
#[tokio::test(start_paused = true)]
async fn a_line_that_joins_an_early_turn_takes_the_startup_warnings_down() {
    let desk = warned(&["fix it"]).await;
    desk.host.session().begins();
    desk.until("running", |desk| desk.shared.app().turn.is_some())
        .await;
    assert!(desk.still_warns());

    desk.sends("use tabs");
    settled().await;
    desk.shows("use tabs").await;
    assert!(!desk.still_warns());
}

/// A command of the person's own is not the line that says they have read the warning, and
/// neither is the early line that goes after it.
#[tokio::test(start_paused = true)]
async fn a_command_behind_early_lines_leaves_the_startup_warnings_up() {
    let desk = warned(&["fix it", "then test it"]).await;
    desk.sends("/help");
    desk.host.session().finish_turn(TurnReason::Completed);
    desk.until("the second is sent", |desk| desk.host.took().len() == 2)
        .await;
    settled().await;
    assert!(desk.still_warns());
}

/// Text that was pasted is the model's to read, and still is once it has come back.
#[tokio::test(start_paused = true)]
async fn a_pasted_slash_is_still_words_when_it_comes_back() {
    for behind in [None, Some("more")] {
        let desk = Desk::new();
        *desk.host.unplaced.lock().expect("not poisoned") =
            Some(Error::Other("the worktree could not be made".to_owned()));
        desk.typed
            .send(Ok(Input::Paste("/x".to_owned())))
            .expect("the surface reads keys");
        desk.press(KeyCode::Enter, KeyModifiers::NONE);
        if let Some(line) = behind {
            desk.sends(line);
        }
        desk.host.goes_on();
        desk.shows("the worktree could not be made").await;
        let field = behind.map_or_else(|| "/x".to_owned(), |line| format!("/x\n{line}"));
        desk.draft_is(&field).await;
        assert!(!desk.shared.app().input.typed_at(0), "{behind:?}");

        desk.press(KeyCode::Enter, KeyModifiers::NONE);
        desk.until("sent", |desk| !desk.host.took().is_empty())
            .await;
        assert_eq!(desk.host.took(), [field], "{behind:?}");
    }
}

/// A project that goes on without its config is not the one the lines were written for.
#[tokio::test(start_paused = true)]
async fn lines_sent_before_a_declined_answer_come_back_unsent() {
    let desk = Desk::new();
    desk.sends("!make");
    desk.sends("fix it");
    desk.host.startup.comes_to(Ok(question()));
    desk.shows("Trust this project?").await;
    desk.press(KeyCode::Esc, KeyModifiers::NONE);
    desk.host.answered.comes_to(Ok(StartupAnswer::proceed()));
    desk.host.open.comes_to(Ok(()));
    desk.ready().await;

    desk.draft_is("fix it").await;
    let why = "the project is not trusted";
    assert_eq!(desk.notices(), [unsent(why), unrun(why)]);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(desk.host.took().is_empty(), "{:?}", desk.host.took());
    assert_eq!(desk.shared.app().history.entries(), ["!make"]);
}

/// The lines were written for the agent, and the session it runs in is another one.
#[tokio::test(start_paused = true)]
async fn an_agent_is_shown_in_the_session_it_runs_in_which_takes_no_line_for_it() {
    let desk = Desk::new();
    desk.sends("look again");
    let agent = SessionId::new("of agent 1");
    *desk.host.agent.lock().expect("not poisoned") = Some(agent);
    desk.host.goes_on();
    desk.ready().await;

    desk.draft_is("look again").await;
    assert_eq!(desk.notices(), [unsent("the agent runs in this session")]);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(desk.host.took().is_empty(), "{:?}", desk.host.took());
    assert!(desk.shared.app().agents.is_some(), "its screen is up");
}

/// What the command runs under the lines that wait behind it, and whether they go.
async fn behind(command: Arc<SlashCommandEntry>) -> Desk {
    let desk = Desk::new();
    desk.sends("/nightly");
    desk.sends("then this");
    desk.host
        .settles(StartupAnswer::proceed().with_commands(Some(vec![command])));
    desk.host.open.comes_to(Ok(()));
    desk
}

/// A warning is how a command that can be cancelled says its work failed. One from
/// before the command ran says no such thing.
#[tokio::test(start_paused = true)]
async fn what_waits_behind_a_command_that_does_its_work_is_sent() {
    for (command, warned_before) in [
        (entry(Nightly(Goes::Through, false)), false),
        (entry(Nightly(Goes::Through, true)), true),
    ] {
        let desk = Desk::new();
        if warned_before {
            desk.shared
                .warn(&Warning::new("an earlier warning", "read it"));
        }
        desk.sends("/nightly");
        desk.sends("then this");
        desk.host
            .settles(StartupAnswer::proceed().with_commands(Some(vec![command])));
        desk.host.open.comes_to(Ok(()));
        desk.until("sent", |desk| !desk.host.took().is_empty())
            .await;
        assert_eq!(desk.host.took(), ["then this"]);
        assert_eq!(desk.shared.app().input.text(), "");
    }
}

#[tokio::test(start_paused = true)]
async fn what_waits_behind_a_command_that_fails_is_not_sent() {
    for (command, said) in [
        (entry(Unloadable("nightly")), "the skill file is missing"),
        (entry(Quiet("other")), "there is no /nightly"),
        (entry(Nightly(Goes::Fails, true)), "compaction failed"),
    ] {
        let desk = behind(command).await;
        desk.shows(said).await;
        desk.draft_is("then this").await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(desk.host.took().is_empty(), "{said}");
        assert!(desk.shared.app().waiting.texts().next().is_none(), "{said}");
        assert_eq!(desk.notices(), [unsent("/nightly failed")], "{said}");
    }
}

#[tokio::test(start_paused = true)]
async fn what_waits_behind_a_command_that_is_cancelled_is_not_sent() {
    let desk = behind(entry(Nightly(Goes::Waits, true))).await;
    desk.shows("Compaction is running").await;
    desk.press(KeyCode::Esc, KeyModifiers::NONE);
    desk.draft_is("then this").await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(desk.host.took().is_empty());
    assert_eq!(desk.notices(), [unsent("/nightly was cancelled")]);
}

/// A command that goes as a compaction does, under the name the lines were sent to, and
/// that can be cancelled when the flag says so.
struct Nightly(Goes, bool);

#[async_trait]
impl SlashCommand for Nightly {
    fn name(&self) -> &str {
        "nightly"
    }

    fn summary(&self) -> &str {
        "compacts"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    fn cancellable(&self) -> bool {
        self.1
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        Compacts(self.0).run(args, services, session).await
    }
}

/// A `!` with nothing after it is refused, and is a line that failed like any other.
#[tokio::test(start_paused = true)]
async fn what_waits_behind_an_empty_shell_line_is_not_sent() {
    let desk = Desk::new();
    desk.sends("!");
    desk.sends("then this");
    desk.host.goes_on();
    desk.shows("there is no command after the !").await;
    desk.draft_is("then this").await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(desk.host.took().is_empty());
    assert_eq!(desk.notices(), [unsent("of the error above")]);
}

/// The lines are sent before there is a session, and the first of them is released into it.
async fn released(lines: &[&str], set_up: impl FnOnce(&FakeTree)) -> Desk {
    let desk = Desk::new();
    set_up(desk.host.session());
    for line in lines {
        desk.sends(line);
    }
    // Or the session opens on some of them, and the rest are typed at it.
    desk.until("held", |desk| desk.waiting() == lines.len())
        .await;
    desk.host.goes_on();
    desk.until("released", |desk| !desk.host.took().is_empty())
        .await;
    desk
}

/// Give the surface time to send more than it should.
pub(crate) async fn settled() {
    for _ in 0..2000 {
        a_millisecond().await;
    }
}

/// Let a box stand until it takes an answer, which goes by the clock on the wall.
pub(crate) async fn stood() {
    let since = std::time::Instant::now();
    while since.elapsed() < SETTLE + Duration::from_millis(100) {
        std::thread::sleep(Duration::from_millis(1));
        a_millisecond().await;
    }
}

/// Let a millisecond go by on a paused clock.
///
/// The clock moves on by itself when nothing is left to do, which is never while a command
/// sits on the blocking pool. A beat for each millisecond that really passes moves it then.
pub(crate) async fn a_millisecond() {
    const STEP: Duration = Duration::from_millis(1);
    thread_local!(static BEATS: Arc<Notify> = {
        let beats = Arc::new(Notify::new());
        let heard = Arc::downgrade(&beats);
        std::thread::spawn(move || {
            while let Some(beats) = heard.upgrade() {
                beats.notify_one();
                drop(beats);
                std::thread::sleep(STEP);
            }
        });
        beats
    });
    let beats = BEATS.with(Arc::clone);
    tokio::select! {
        () = tokio::time::sleep(STEP) => {}
        () = beats.notified() => tokio::time::advance(STEP).await,
    }
}

impl Desk {
    /// Take the first row of a list that came up while the person could be writing: it has
    /// none marked, and takes no key until it has stood for a while.
    async fn takes_the_first_row(&self) {
        stood().await;
        self.press(KeyCode::Down, KeyModifiers::NONE);
        self.press(KeyCode::Enter, KeyModifiers::NONE);
    }

    pub(crate) fn recall(&self) -> Vec<String> {
        self.shared.app().history.entries().to_vec()
    }

    /// What was said of the lines that were not sent, in the order it was said.
    pub(crate) fn notices(&self) -> Vec<String> {
        let app = self.shared.app();
        let notes = app.blocks.iter().filter_map(|block| match block {
            crate::app::Block::Note { text, .. } => Some(text.clone()),
            _ => None,
        });
        notes
            .filter(|note| note.contains(" not sent") || note.contains(" not run"))
            .collect()
    }

    pub(crate) fn waiting(&self) -> usize {
        self.shared.app().waiting.texts().count()
    }
}

/// A line waits for the one ahead of it to have done its work, a prompt behind a prompt
/// included, and then goes.
#[tokio::test(start_paused = true)]
async fn each_held_line_goes_once_the_turn_ahead_of_it_completes() {
    let desk = released(&["one", "two", "!make"], |_| {}).await;
    settled().await;
    assert_eq!(desk.host.took(), ["one"], "the turn is running");

    desk.host.session().finish_turn(TurnReason::Completed);
    desk.until("the second", |desk| desk.host.took().len() == 2)
        .await;
    settled().await;
    assert_eq!(desk.host.took(), ["one", "two"]);

    desk.host.session().finish_turn(TurnReason::Completed);
    desk.until("the command", |desk| desk.host.took().len() == 3)
        .await;
    assert_eq!(desk.host.took(), ["one", "two", "!make"]);
}

#[tokio::test(start_paused = true)]
async fn what_waits_behind_a_turn_that_does_not_complete_comes_back() {
    for (reason, why) in [
        (TurnReason::Interrupted, "the turn above was cancelled"),
        (TurnReason::Error, "the turn above failed"),
        (TurnReason::Stopped, "the turn above did not report success"),
    ] {
        let desk = released(&["fix it", "!make", "and this"], |_| {}).await;
        desk.host.session().finish_turn(reason);
        desk.draft_is("and this").await;
        settled().await;
        assert_eq!(desk.host.took(), ["fix it"], "{reason:?}");
        assert!(desk.recall().contains(&"!make".to_owned()), "{reason:?}");
        assert_eq!(desk.waiting(), 0, "{reason:?}");
        assert_eq!(desk.notices(), [unsent(why), unrun(why)], "{reason:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn what_waits_behind_a_prompt_the_session_would_not_take_comes_back() {
    let desk = Desk::new();
    *desk.host.session().refuses.lock().expect("not poisoned") =
        Some("the session is full".to_owned());
    desk.sends("fix it");
    desk.sends("!make");
    desk.host.goes_on();
    desk.shows("the session is full").await;
    desk.until("given back", |desk| desk.waiting() == 0).await;
    settled().await;
    assert!(desk.host.took().is_empty(), "{:?}", desk.host.took());
    desk.draft_is("fix it").await;
    assert!(desk.recall().contains(&"!make".to_owned()));
    let why = "of the error above";
    assert_eq!(
        desk.notices(),
        [unsent(why), unrun(why)],
        "no turn failed, for there was none"
    );
}

/// A command of the person's that was cancelled, timed out, or could not run, and one
/// whose end nobody reports, leave nothing to go on.
#[tokio::test(start_paused = true)]
async fn what_waits_behind_a_shell_command_that_did_not_run_to_its_end_comes_back() {
    let outcome = |exit: Option<i32>| ExecOutcome::new(1, "").with_exit_code(exit);
    for (name, exits, why) in [
        (
            "stopped",
            Some(outcome(Some(0)).with_interrupted(true)),
            "!make was cancelled",
        ),
        (
            "timed out",
            Some(outcome(None).with_timed_out(true)),
            "!make failed",
        ),
        ("could not run", Some(outcome(None)), "!make failed"),
        ("nothing said of it", None, "!make did not report success"),
    ] {
        let desk = released(&["!make", "!touch mark", "fix it"], |session| {
            *session.exits.lock().expect("not poisoned") = exits;
        })
        .await;
        desk.until(name, |desk| desk.shared.app().input.text() == "fix it")
            .await;
        settled().await;
        assert_eq!(desk.host.took(), ["!make"], "{name}");
        assert!(desk.recall().contains(&"!touch mark".to_owned()), "{name}");
        assert_eq!(desk.waiting(), 0, "{name}");
        assert_eq!(desk.notices(), [unsent(why), unrun(why)], "{name}");
    }
}

#[tokio::test(start_paused = true)]
async fn what_waits_behind_a_shell_command_that_succeeds_is_sent() {
    let desk = released(&["!make", "!touch mark", "fix it"], |_| {}).await;
    desk.until("all sent", |desk| desk.host.took().len() == 3)
        .await;
    assert_eq!(desk.host.took(), ["!make", "!touch mark", "fix it"]);
}

/// A command that ran to a failing end of its own holds back the commands behind it, for
/// good, and lets the words go.
#[tokio::test(start_paused = true)]
async fn a_shell_command_that_exits_non_zero_holds_commands_and_sends_words() {
    let outcome = |exit: Option<i32>| ExecOutcome::new(1, "").with_exit_code(exit);
    for exits in [outcome(Some(101)), outcome(None).with_signal(Some(9))] {
        let desk = released(
            &["!cargo test", "!git push", "fix the failures", "/nightly"],
            |session| {
                *session.exits.lock().expect("not poisoned") = Some(exits.clone());
            },
        )
        .await;
        desk.until("the words", |desk| desk.host.took().len() >= 2)
            .await;
        assert_eq!(
            desk.notices(),
            ["2 commands were not run because !cargo test failed; \
                 Up brings them back from input history"]
        );
        desk.host.session().finish_turn(TurnReason::Completed);
        settled().await;
        assert_eq!(
            desk.host.took(),
            ["!cargo test", "fix the failures"],
            "{exits:?}"
        );
        assert_eq!(
            desk.recall(),
            ["!cargo test", "!git push", "/nightly", "fix the failures"],
            "{exits:?}"
        );
        assert_eq!(desk.shared.app().input.text(), "", "{exits:?}");
        assert_eq!(desk.waiting(), 0, "{exits:?}");
    }
}

/// The words that go after a command failed are still held to their own turn.
#[tokio::test(start_paused = true)]
async fn words_sent_after_a_failed_command_are_held_to_their_own_turn() {
    let desk = released(&["!false", "explain", "then this"], |session| {
        *session.exits.lock().expect("not poisoned") =
            Some(ExecOutcome::new(1, "").with_exit_code(Some(1)));
    })
    .await;
    desk.until("the words", |desk| desk.host.took().len() >= 2)
        .await;
    desk.host.session().finish_turn(TurnReason::Interrupted);
    desk.draft_is("then this").await;
    settled().await;
    assert_eq!(desk.host.took(), ["!false", "explain"]);
}

/// What a command of a plugin's does, as the surface sees it.
#[derive(Clone, Copy, Debug)]
enum Did {
    Nothing,
    Says,
    SaysDone,
    Warns,
    Prints,
    WarnsAndPrints,
    AsksAndPrints,
    Pages,
    PagesAndAsks,
    AsksAndPages,
    Floats(bool),
}

struct Does(Did);

#[async_trait]
impl SlashCommand for Does {
    fn name(&self) -> &str {
        "does"
    }

    fn summary(&self) -> &str {
        "does"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let warning = Warning::new("it is not so", "try again");
        let rows = vec![PickItem::new("Keep"), PickItem::new("Remove")];
        let page = Page::text("What it takes", "words");
        match self.0 {
            Did::Nothing => {}
            Did::Says => services.notice(NoticeKind::Feedback, "nothing was changed"),
            Did::SaysDone => {
                services.done();
                services.notice(NoticeKind::Feedback, "it is changed");
            }
            Did::Warns => services.warn(&warning),
            Did::Prints => services.print("the report"),
            Did::WarnsAndPrints => {
                services.warn(&warning);
                services.print("the report");
            }
            Did::AsksAndPrints => {
                services.pick("Remove it?", rows).await?;
                services.print("the report");
            }
            Did::Pages => services.page(page).await?,
            Did::PagesAndAsks => {
                services.page(page).await?;
                services.pick("Remove it?", rows).await?;
            }
            Did::AsksAndPages => {
                services.pick("Remove it?", rows).await?;
                services.page(page).await?;
            }
            Did::Floats(answers) => {
                let reply = async move {
                    match answers {
                        true => Ok("yes".to_owned()),
                        false => Err(Error::Other("no answer came".to_owned())),
                    }
                };
                services.aside("A side question", Box::pin(reply)).await?;
            }
        }
        Ok(())
    }
}

/// A surface where `/does` and a line behind it were sent early.
fn behind_does(did: Did) -> Desk {
    let desk = Desk::new();
    desk.sends("/does");
    desk.sends("then this");
    desk.host
        .settles(StartupAnswer::proceed().with_commands(Some(vec![entry(Does(did))])));
    desk.host.open.comes_to(Ok(()));
    desk
}

#[tokio::test(start_paused = true)]
async fn what_waits_behind_a_command_seen_to_do_its_work_is_sent() {
    for did in [
        Did::SaysDone,
        Did::Prints,
        Did::WarnsAndPrints,
        Did::Floats(true),
    ] {
        let desk = behind_does(did);
        desk.until("sent", |desk| !desk.host.took().is_empty())
            .await;
        assert_eq!(desk.host.took(), ["then this"], "{did:?}");
    }
}

/// A command answers `Ok` when it refuses as well, so one that was not seen to do
/// anything holds what waits behind it.
#[tokio::test(start_paused = true)]
async fn what_waits_behind_a_command_not_seen_to_do_its_work_comes_back() {
    for did in [Did::Nothing, Did::Says, Did::Warns, Did::Floats(false)] {
        let desk = behind_does(did);
        desk.draft_is("then this").await;
        settled().await;
        assert!(desk.host.took().is_empty(), "{did:?}");
        let why = match did {
            Did::Floats(_) => "/does failed",
            _ => "/does did not report success",
        };
        assert_eq!(desk.notices(), [unsent(why)], "{did:?}");
    }
}

/// A list left with `Esc`, and a command that asked before it printed what it kept.
#[tokio::test(start_paused = true)]
async fn what_waits_behind_a_question_comes_back_unless_something_was_done() {
    for key in [KeyCode::Esc, KeyCode::Enter] {
        let desk = behind_does(Did::AsksAndPrints);
        desk.shows("Remove it?").await;
        match key {
            KeyCode::Enter => desk.takes_the_first_row().await,
            _ => desk.press(key, KeyModifiers::NONE),
        }
        desk.draft_is("then this").await;
        settled().await;
        assert!(desk.host.took().is_empty(), "{key:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn what_waits_behind_a_page_is_sent_once_it_is_closed() {
    let desk = behind_does(Did::Pages);
    desk.shows("What it takes").await;
    desk.press(KeyCode::Esc, KeyModifiers::NONE);
    desk.until("sent", |desk| !desk.host.took().is_empty())
        .await;
    assert_eq!(desk.host.took(), ["then this"]);
}

/// A page says no more of how the question went than printed text does, so keeping what
/// the command offered to remove holds what waits, whichever of the two came first.
#[tokio::test(start_paused = true)]
async fn what_waits_behind_a_page_and_a_question_comes_back() {
    let read = ("What it takes", KeyCode::Esc);
    let keep = ("Remove it?", KeyCode::Enter);
    for (did, steps) in [
        (Did::PagesAndAsks, [read, keep]),
        (Did::AsksAndPages, [keep, read]),
    ] {
        let desk = behind_does(did);
        for (shown, key) in steps {
            desk.shows(shown).await;
            match key {
                KeyCode::Enter => desk.takes_the_first_row().await,
                _ => desk.press(key, KeyModifiers::NONE),
            }
        }
        desk.draft_is("then this").await;
        settled().await;
        assert!(desk.host.took().is_empty(), "{did:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn what_waits_behind_a_builtin_that_refuses_comes_back() {
    for (line, said) in [
        ("/resume nosuchsession", "There is no session"),
        ("/theme bogus", "No theme is named bogus"),
        ("/changelog", "No changelog is installed"),
        ("/help nosuch", "There is no command named /nosuch"),
    ] {
        let desk = released_command(line);
        desk.shows(said).await;
        desk.until(line, |desk| desk.shared.app().input.text() == "then this")
            .await;
        settled().await;
        assert!(desk.host.took().is_empty(), "{line}");
    }
}

#[tokio::test(start_paused = true)]
async fn what_waits_behind_a_builtin_that_does_its_work_is_sent() {
    for line in ["/help quit", "/theme light", "/agents"] {
        let desk = released_command(line);
        desk.until(line, |desk| !desk.host.took().is_empty()).await;
        assert_eq!(desk.host.took(), ["then this"], "{line}");
    }
}

fn released_command(line: &str) -> Desk {
    let desk = Desk::new();
    desk.shared.replace_slash_commands(Vec::new());
    desk.sends(line);
    desk.sends("then this");
    desk.host.goes_on();
    desk
}

#[tokio::test(start_paused = true)]
async fn what_waits_behind_a_list_left_with_escape_comes_back() {
    for (line, title) in [("/resume", "Open which session?"), ("/theme", "Theme")] {
        let desk = Desk::new();
        desk.shared.replace_slash_commands(Vec::new());
        *desk.host.stored.lock().expect("not poisoned") =
            vec![meta("01AAAAAAAAAAAAAAAAAAAAAAAA", Some("an old one"))];
        desk.sends(line);
        desk.sends("then this");
        desk.host.goes_on();
        desk.shows(title).await;
        desk.press(KeyCode::Esc, KeyModifiers::NONE);
        desk.draft_is("then this").await;
        settled().await;
        assert!(desk.host.took().is_empty(), "{line}");
    }
}

/// A line sent behind a `/resume` is for the session it resumes, never the one left.
#[tokio::test(start_paused = true)]
async fn what_waits_behind_a_resume_goes_to_the_resumed_session() {
    let id = "01AAAAAAAAAAAAAAAAAAAAAAAA";
    let resumed = FakeTree::of([]);
    let desk = Desk::new();
    desk.shared.replace_slash_commands(Vec::new());
    *desk.host.stored.lock().expect("not poisoned") = vec![meta(id, Some("an old one"))];
    desk.sends(&format!("/resume {id}"));
    desk.sends("then this");
    desk.host.goes_on();
    desk.ready().await;
    *desk.host.other.lock().expect("not poisoned") = Some(Arc::clone(&resumed));
    desk.host.open.comes_to(Ok(()));

    desk.until("sent", |_| {
        !resumed.took.lock().expect("not poisoned").is_empty()
    })
    .await;
    assert_eq!(*resumed.took.lock().expect("not poisoned"), ["then this"]);
    assert!(desk.host.took().is_empty(), "{:?}", desk.host.took());
}

/// The box a side question floats can be closed before the answer is in.
#[tokio::test(start_paused = true)]
async fn what_waits_behind_a_box_closed_before_its_answer_comes_back() {
    let desk = Desk::new();
    desk.sends("/does");
    desk.sends("then this");
    desk.host
        .settles(StartupAnswer::proceed().with_commands(Some(vec![entry(Waits)])));
    desk.host.open.comes_to(Ok(()));
    desk.shows("A side question").await;
    settled().await;
    assert!(desk.host.took().is_empty(), "the answer is not in");
    desk.press(KeyCode::Esc, KeyModifiers::NONE);
    desk.draft_is("then this").await;
    settled().await;
    assert!(desk.host.took().is_empty());
}

/// Floats a box whose answer never comes.
struct Waits;

#[async_trait]
impl SlashCommand for Waits {
    fn name(&self) -> &str {
        "does"
    }

    fn summary(&self) -> &str {
        "waits"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        services
            .aside("A side question", Box::pin(std::future::pending()))
            .await
    }
}

/// Ctrl+C on an empty prompt, and the word for it. The terminal is the person's again
/// at once, and a session that opens after that is closed.
#[tokio::test(start_paused = true)]
async fn a_session_that_opens_after_the_person_left_is_closed() {
    for leave in ["", "/quit"] {
        let desk = Desk::new();
        desk.host.settles(StartupAnswer::proceed());
        desk.until("asked for the session", |desk| desk.host.open.asked())
            .await;
        match leave {
            "" => desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL),
            line => desk.sends(line),
        }
        desk.until("gone", |desk| desk.shared.gone()).await;
        assert!(!desk.running.is_finished(), "it is still being opened");
        let host = Arc::clone(&desk.host);
        host.open.comes_to(Ok(()));
        assert_eq!(desk.ends().await, Ok(0), "{leave:?}");
        assert_eq!(host.closed(), [EndReason::Completed], "{leave:?}");
        assert!(host.left().is_empty(), "{leave:?}");
        assert!(host.took().is_empty());
    }
}

/// One that is served to its surfaces may be at work, or be shown by another of them, which
/// nobody was asked about. One at rest that nobody else shows ends, as it would on screen.
#[tokio::test(start_paused = true)]
async fn a_session_that_the_person_left_goes_on_unless_it_is_at_rest() {
    let at_rest = servo_agent_plugin_sdk::Standing::default().with_empty(true);
    for (surfaces, standing, goes_on) in [
        (1, servo_agent_plugin_sdk::Standing::default(), true),
        (2, at_rest, true),
        (1, at_rest, false),
    ] {
        let desk = Desk::new();
        desk.host.settles(StartupAnswer::proceed());
        desk.until("asked for the session", |desk| desk.host.open.asked())
            .await;
        desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
        desk.until("gone", |desk| desk.shared.gone()).await;
        let host = Arc::clone(&desk.host);
        *host.session().hosted.lock().expect("one at a time") = Some((surfaces, standing));
        host.open.comes_to(Ok(()));
        assert_eq!(desk.ends().await, Ok(0));
        let (left, closed) = match goes_on {
            true => (vec![EndReason::Completed], vec![]),
            false => (vec![], vec![EndReason::Completed]),
        };
        assert_eq!(host.left(), left, "{surfaces} {standing:?}");
        assert_eq!(host.closed(), closed, "{surfaces} {standing:?}");
    }
}

/// Settling a project can take as long as a slow disk does, and nobody waits for it who
/// asked to leave.
#[tokio::test(start_paused = true)]
async fn leaving_does_not_wait_for_the_project() {
    let desk = Desk::new();
    desk.sends("fix it");
    desk.until("asked for the project", |desk| desk.host.startup.asked())
        .await;
    desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
    let host = Arc::clone(&desk.host);
    assert_eq!(desk.ends().await, Ok(0));
    assert!(!host.open.asked() && host.took().is_empty());
}

/// What the person agreed to is written down by the host as it goes on, so that is seen
/// through, and the session they no longer want is not opened after it.
#[tokio::test(start_paused = true)]
async fn an_answer_is_seen_through_when_the_person_leaves_after_it() {
    let desk = Desk::new();
    desk.host.startup.comes_to(Ok(question()));
    desk.shows("Trust this project?").await;
    desk.shared.app().read_the_startup_question();
    desk.press(KeyCode::Down, KeyModifiers::NONE);
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.until("answered", |desk| desk.host.answered.asked())
        .await;
    desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
    desk.until("gone", |desk| desk.shared.gone()).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!desk.running.is_finished(), "it is still being written");

    let host = Arc::clone(&desk.host);
    host.answered.comes_to(Ok(StartupAnswer::proceed()));
    assert_eq!(desk.ends().await, Ok(0));
    assert!(!host.open.asked());
}

#[tokio::test(start_paused = true)]
async fn a_termination_signal_leaves_at_any_point_of_the_opening() {
    let desk = Desk::new();
    desk.sends("fix it");
    desk.until("asked for the project", |desk| desk.host.startup.asked())
        .await;
    desk.signals.raise();
    let host = Arc::clone(&desk.host);
    assert_eq!(desk.ends().await, Ok(3), "while the project is settled");
    assert!(!host.open.asked());

    let desk = Desk::new();
    desk.host.startup.comes_to(Ok(question()));
    desk.shows("Trust this project?").await;
    desk.signals.raise();
    let host = Arc::clone(&desk.host);
    assert_eq!(desk.ends().await, Ok(3), "while the question is up");
    assert!(!host.answered.asked(), "nobody answered it");

    let desk = Desk::new();
    desk.host.settles(StartupAnswer::proceed());
    desk.until("asked for the session", |desk| desk.host.open.asked())
        .await;
    desk.signals.raise();
    desk.until("gone", |desk| desk.shared.gone()).await;
    let host = Arc::clone(&desk.host);
    host.open.comes_to(Ok(()));
    assert_eq!(desk.ends().await, Ok(3), "while the session is opened");
    assert_eq!(host.left(), [EndReason::Interrupted]);
    assert!(host.closed().is_empty(), "nobody chose to end it");
}

/// A terminal that is gone has nobody at it, and says so rather than waiting for a key.
#[tokio::test(start_paused = true)]
async fn a_terminal_that_closes_ends_the_opening() {
    let mut desk = Desk::new();
    desk.until("asked for the project", |desk| desk.host.startup.asked())
        .await;
    let (typed, _) = mpsc::unbounded_channel();
    desk.typed = typed;
    let host = Arc::clone(&desk.host);
    assert_eq!(
        desk.ends().await,
        Err(Error::Other("the terminal was closed".to_owned()))
    );
    assert!(!host.open.asked());
}

/// A frame is one a prompt goes from at once only when there is a session.
#[tokio::test(start_paused = true)]
async fn only_a_frame_with_a_session_behind_it_is_a_ready_one() {
    let desk = Desk::new();
    desk.writes("hi");
    desk.shows("hi").await;
    assert!(!desk.shared.is_attached());
    desk.host.goes_on();
    desk.ready().await;
    assert!(desk.shared.is_attached());
}

/// Without a terminal there is nobody to ask and nothing to draw on, but what the host
/// has to say about the project is still the first thing wrong.
#[tokio::test(start_paused = true)]
async fn without_a_terminal_the_project_is_still_what_is_reported_first() {
    let broken = Error::Other("the config is not JSON".to_owned());
    let nowhere = Error::Other("no terminal".to_owned());
    let run = |host: &Arc<Host>| {
        let caps = Capabilities {
            sessions: Arc::clone(host) as Arc<dyn Sessions>,
            control: Some(Arc::clone(host) as Arc<dyn SessionControl>),
            surfaces: None,
            providers: None,
        };
        let nowhere = nowhere.clone();
        async move {
            let signals = Signals::none();
            without_terminal(caps, FrontendStart::default(), &signals, nowhere).await
        }
    };

    let host = Arc::new(Host::default());
    host.startup.comes_to(Err(broken.clone()));
    assert_eq!(run(&host).await, Err(broken));

    let host = Arc::new(Host::default());
    host.startup.comes_to(Ok(question()));
    assert_eq!(run(&host).await, Err(nowhere.clone()));
    assert!(!host.answered.asked(), "nobody was there to agree");

    let host = Arc::new(Host::default());
    host.goes_on();
    assert_eq!(run(&host).await, Err(nowhere.clone()));
    assert_eq!(host.left(), [EndReason::Error], "it is given back");
    assert!(host.closed().is_empty(), "nobody chose to end it");

    let host = Arc::new(Host::default());
    host.settles(StartupAnswer::stop());
    assert_eq!(run(&host).await, Ok(0));
}

/// The terminal answers what it was asked when it likes, and until then no key is read:
/// they are kept for whoever reads after it. Leaving waits for it, but not for ever.
#[tokio::test(start_paused = true)]
async fn a_key_waits_for_the_terminals_answer_and_leaving_does_not_wait_for_ever() {
    let (answer, answered) = oneshot::channel::<bool>();
    let sessions = Arc::new(Host::default()) as Arc<dyn Sessions>;
    let shared = Shared::detached(App::new(String::new(), History::at(None)), sessions);
    let key = Input::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
    let keys = futures::stream::iter([Ok(key.clone())]).chain(futures::stream::pending());
    shared.read_with(Keyboard::asked(answered, keys.boxed()));

    let early = tokio::time::timeout(Duration::from_secs(1), shared.next_key()).await;
    assert!(early.is_err(), "the terminal has not answered");
    let began = tokio::time::Instant::now();
    shared.give_back().await;
    assert_eq!(began.elapsed(), Duration::from_millis(500));

    answer.send(true).expect("it is waited for");
    assert_eq!(shared.next_key().await, Some(key), "the key was kept");
    let began = tokio::time::Instant::now();
    shared.give_back().await;
    assert_eq!(began.elapsed(), Duration::ZERO, "it has answered");
}

/// No key is read until the terminal says what it can do, which can be long after the
/// question came up: what was typed meanwhile was typed at something else, and however
/// late it is read it grants nothing.
#[tokio::test(start_paused = true)]
async fn keys_typed_before_the_terminal_answered_grant_nothing() {
    let mut desk = Desk::new();
    let (answer, answered) = oneshot::channel::<bool>();
    let (typed, mut keys) = mpsc::unbounded_channel();
    let keys = futures::stream::poll_fn(move |cx| keys.poll_recv(cx)).boxed();
    desk.shared.read_with(Keyboard::asked(answered, keys));
    desk.typed = typed;
    desk.host.startup.comes_to(Ok(question()));
    desk.shows("Trust this project?").await;
    desk.press(KeyCode::Down, KeyModifiers::NONE);
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.writes("x");

    stood().await;
    answer.send(false).expect("it is waited for");
    // Keys are read in order, so the last one says the others were.
    desk.draft_is("x").await;
    assert!(!desk.host.answered.asked(), "nothing was granted");
    assert_eq!(desk.shared.app().startup_pick, None);

    // Typed at the question, the same keys answer it.
    stood().await;
    desk.press(KeyCode::Down, KeyModifiers::NONE);
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.until("answered", |desk| desk.host.answered.asked())
        .await;
    assert_eq!(*desk.host.agreed.lock().expect("not poisoned"), [true]);
}

/// One session that runs and a saved one, each in a project of its own.
fn two_sessions() -> Arc<FakeLibrary> {
    let since = "2026-01-01T00:00:00.000Z";
    let here = std::env::current_dir().expect("a directory");
    let state = servo_agent_plugin_sdk::RunningState::Idle;
    FakeLibrary::of(
        [runs("api", "Rate limiter", "/work/api", state, since, "")],
        [saved(
            "docs",
            "Docs search",
            &here.display().to_string(),
            since,
        )],
    )
}

/// A desk with a session on it and others to go to.
async fn among_others() -> Desk {
    let desk = Desk::on(FrontendStart::default(), Some(two_sessions()), None, None);
    desk.shared.replace_slash_commands(Vec::new());
    desk.host.goes_on();
    desk.ready().await;
    desk
}

fn named(id: &str) -> Arc<FakeTree> {
    let tree = FakeTree::of([]);
    *tree.id.lock().expect("not poisoned") = SessionId::new(id);
    tree
}

impl Desk {
    /// The next session that is opened is `session`.
    fn opens(&self, session: &Arc<FakeTree>) {
        *self.host.other.lock().expect("not poisoned") = Some(Arc::clone(session));
        self.host.open.comes_to(Ok(()));
    }

    async fn lists(&self) {
        self.press(KeyCode::Char('g'), KeyModifiers::CONTROL);
        self.shows("Docs search").await;
    }

    async fn list_is_gone(&self) {
        self.until("gone", |desk| desk.shared.app().sessions.is_none())
            .await;
    }
}

/// What was not sent stays with the session it was written in.
#[tokio::test(start_paused = true)]
async fn each_session_keeps_what_was_not_sent_in_it() {
    let desk = among_others().await;
    let first = Arc::clone(desk.host.session());
    let second = named("api");
    desk.writes("for the first");
    desk.lists().await;
    desk.opens(&second);
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.list_is_gone().await;
    desk.draft_is("").await;
    assert!(
        desk.host
            .settled_in
            .lock()
            .expect("not poisoned")
            .is_empty(),
        "one that runs has settled its project"
    );

    desk.writes("for the second");
    desk.lists().await;
    desk.writes("/docs");
    desk.opens(&first);
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.list_is_gone().await;
    desk.draft_is("for the first").await;
    assert_eq!(desk.host.settled_in.lock().expect("not poisoned").len(), 1);

    desk.lists().await;
    desk.opens(&second);
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.list_is_gone().await;
    desk.draft_is("for the second").await;
}

/// The screen goes away as it came, with nothing changed under it.
#[tokio::test(start_paused = true)]
async fn leaving_the_list_leaves_the_session_as_it_was() {
    for line in [None, Some("/sessions"), Some("/resume")] {
        let desk = among_others().await;
        match line {
            Some(line) => {
                desk.sends(line);
                desk.shows("Docs search").await;
            }
            None => {
                desk.writes("half a line");
                desk.lists().await;
            }
        }
        desk.press(KeyCode::Esc, KeyModifiers::NONE);
        desk.list_is_gone().await;
        desk.draft_is(line.map_or("half a line", |_| "")).await;
        assert!(desk.host.left().is_empty());
    }
}

/// A line sent behind `/sessions` while the session was still opening was not meant for it.
#[tokio::test(start_paused = true)]
async fn what_waits_behind_the_list_is_not_sent_to_the_session_under_it() {
    let desk = Desk::on(FrontendStart::default(), Some(two_sessions()), None, None);
    desk.shared.replace_slash_commands(Vec::new());
    desk.sends("/sessions");
    desk.sends("then this");
    desk.host.goes_on();
    desk.shows("Docs search").await;
    desk.press(KeyCode::Esc, KeyModifiers::NONE);
    desk.draft_is("then this").await;
    settled().await;
    assert!(desk.host.took().is_empty());
}

/// Whoever says no is back at the list, with what they wrote where it was.
#[tokio::test(start_paused = true)]
async fn a_project_that_is_not_trusted_is_asked_about_over_the_list() {
    let desk = among_others().await;
    desk.writes("half a line");
    let ask = |desk: &Desk| {
        *desk.host.elsewhere.lock().expect("not poisoned") = Some(question());
        desk.press(KeyCode::Enter, KeyModifiers::NONE);
    };
    desk.lists().await;
    desk.writes("/docs");
    ask(&desk);
    desk.shows("Trust this project?").await;
    desk.host.answered.comes_to(Ok(StartupAnswer::stop()));
    stood().await;
    desk.press(KeyCode::Esc, KeyModifiers::NONE);
    desk.shows("its project is not trusted").await;
    assert!(desk.shared.app().sessions.is_some());

    ask(&desk);
    desk.shows("Trust this project?").await;
    desk.host.answered.comes_to(Ok(StartupAnswer::proceed()));
    let docs = named("docs");
    desk.opens(&docs);
    desk.takes_the_first_row().await;
    desk.list_is_gone().await;
    desk.draft_is("").await;
    let agreed = desk.host.agreed.lock().expect("not poisoned").clone();
    assert_eq!(agreed, [false, true]);
}

#[tokio::test(start_paused = true)]
async fn one_that_cannot_be_opened_says_why_on_the_list() {
    let desk = among_others().await;
    desk.lists().await;
    let refused = Error::Locked("another servo has it".to_owned());
    desk.host.open.comes_to(Err(refused));
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.shows("another servo has it").await;
    assert!(desk.host.left().is_empty(), "the session is still here");
}

fn at_the_list() -> FrontendStart {
    FrontendStart::default().with_sessions(true)
}

/// Nothing is opened before the person has picked it.
#[tokio::test(start_paused = true)]
async fn a_start_at_the_list_opens_the_session_that_is_picked() {
    let desk = Desk::on(at_the_list(), Some(two_sessions()), None, None);
    desk.shows("Docs search").await;
    settled().await;
    assert!(!desk.host.open.asked() && !desk.host.startup.asked());

    let refused = Error::Locked("another servo has it".to_owned());
    desk.host.open.comes_to(Err(refused));
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.shows("another servo has it").await;

    *desk.host.elsewhere.lock().expect("not poisoned") = Some(question());
    desk.writes("/docs");
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.shows("Trust this project?").await;
    desk.host.answered.comes_to(Ok(StartupAnswer::stop()));
    stood().await;
    desk.press(KeyCode::Esc, KeyModifiers::NONE);
    desk.shows("its project is not trusted").await;

    *desk.host.elsewhere.lock().expect("not poisoned") = Some(question());
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.shows("Trust this project?").await;
    desk.host.answered.comes_to(Ok(StartupAnswer::proceed()));
    desk.host.open.comes_to(Ok(()));
    desk.takes_the_first_row().await;
    desk.ready().await;
    assert!(desk.shared.app().sessions.is_none());
    let resumed = desk.host.resumed.lock().expect("not poisoned");
    let targets: Vec<_> = resumed.iter().map(|opts| opts.target.clone()).collect();
    let id = |id: &str| servo_agent_plugin_sdk::ResumeTarget::Id(id.to_owned());
    assert_eq!(targets, [id("api"), id("docs")]);
}

#[tokio::test(start_paused = true)]
async fn a_start_at_the_list_can_be_left_with_no_session() {
    for (code, held) in [
        (KeyCode::Esc, KeyModifiers::NONE),
        (KeyCode::Char('c'), KeyModifiers::CONTROL),
    ] {
        let desk = Desk::on(at_the_list(), Some(two_sessions()), None, None);
        desk.shows("Docs search").await;
        desk.press(code, held);
        let host = Arc::clone(&desk.host);
        assert_eq!(desk.ends().await.expect("it leaves"), 0);
        assert!(!host.open.asked());
    }
}

/// The session comes after they have left, and goes on without them.
#[tokio::test(start_paused = true)]
async fn leaving_while_one_is_opened_lets_go_of_it() {
    let desk = Desk::on(at_the_list(), Some(two_sessions()), None, None);
    desk.shows("Docs search").await;
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.until("asked for", |desk| desk.host.open.asked()).await;
    desk.press(KeyCode::Esc, KeyModifiers::NONE);
    desk.host.open.comes_to(Ok(()));
    let host = Arc::clone(&desk.host);
    assert_eq!(desk.ends().await.expect("it leaves"), 0);
    assert_eq!(host.left().len() + host.closed().len(), 1);
}

/// The terminal's own end is the first signal, and only one after it says not to wait.
#[cfg(unix)]
#[tokio::test]
async fn the_signal_of_a_terminal_that_went_is_not_somebody_who_will_not_wait() {
    let hangs_up = || async {
        let sent = tokio::process::Command::new("kill")
            .args(["-HUP", &std::process::id().to_string()])
            .status();
        assert!(sent.await.expect("kill runs").success());
    };
    let short = Duration::from_millis(50);
    let mut again = Again::install(true);
    hangs_up().await;
    assert!(tokio::time::timeout(short, again.heard()).await.is_err());
    hangs_up().await;
    let heard = tokio::time::timeout(Duration::from_secs(5), again.heard());
    assert!(heard.await.is_ok());
}
