use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use futures::StreamExt;
use servo_agent_sdk::palette::Role;
use servo_agent_sdk::{
    CommandLevel, CommittedPayload, CreateOpts, Event, FrontendHost, ListFilter, Listing, Placed,
    Presentation, PromptAdornmentEnv, PromptAdornmentSlot, PromptAdornmentSpan, ResumeOpts,
    SessionId, SessionSurfaces, Sessions, SlashCommand,
};
use tokio::sync::Notify;

use super::*;
use crate::agents::fake::{FakeTree, event};
use crate::app::SETTLE;
use crate::frontend::tests::{Compacts, Fixed, Goes, Quiet, Unloadable, entry};
use crate::terminal::Keyboard;

/// Something the host is asked for, which takes until the test says what it came to.
struct Step<T> {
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
    fn comes_to(&self, value: T) {
        *self.came.lock().expect("not poisoned") = Some(value);
        self.told.notify_one();
    }

    fn asked(&self) -> bool {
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
struct Host {
    startup: Step<Result<StartupStep>>,
    answered: Step<Result<StartupAnswer>>,
    /// Whether the person agreed, each time they were asked.
    agreed: Mutex<Vec<bool>>,
    open: Step<Result<()>>,
    /// Why the next session asked about has no place to go, when it has none.
    unplaced: Mutex<Option<Error>>,
    session: OnceLock<Arc<FakeTree>>,
    closed: Mutex<Vec<(SessionId, EndReason)>>,
    /// The surface, and how many frames it had drawn when it asked for the project.
    shared: OnceLock<std::sync::Weak<Shared>>,
    frames: OnceLock<usize>,
    /// What the session says it has, when it can say.
    commands: Mutex<Option<Vec<Arc<SlashCommandEntry>>>>,
    adornments: Mutex<Option<Vec<Arc<dyn PromptAdornment>>>>,
    statuses: Mutex<Option<Vec<Arc<dyn StatusContribution>>>>,
}

impl Host {
    fn session(&self) -> &Arc<FakeTree> {
        self.session.get_or_init(|| FakeTree::of([]))
    }

    fn took(&self) -> Vec<String> {
        self.session().took.lock().expect("not poisoned").clone()
    }

    fn closed(&self) -> Vec<EndReason> {
        let closed = self.closed.lock().expect("not poisoned");
        closed.iter().map(|(_, reason)| *reason).collect()
    }

    /// The project is settled as `answer`, without anything to ask.
    fn settles(&self, answer: StartupAnswer) {
        self.startup.comes_to(Ok(StartupStep::Ready(answer)));
    }

    /// The project is settled and the session opens.
    fn goes_on(&self) {
        self.settles(StartupAnswer::proceed());
        self.open.comes_to(Ok(()));
    }

    async fn opened(&self) -> Result<Opened> {
        self.open.ask().await?;
        Ok(Opened::new(
            Arc::clone(self.session()) as Arc<dyn SessionHandle>
        ))
    }
}

#[async_trait]
impl Sessions for Host {
    async fn create(&self, _opts: CreateOpts) -> Result<Opened> {
        self.opened().await
    }

    async fn resume(&self, _opts: ResumeOpts) -> Result<Opened> {
        self.opened().await
    }

    async fn list(&self, _filter: ListFilter) -> Result<Listing> {
        Ok(Listing::default())
    }

    fn models(&self) -> Vec<String> {
        Vec::new()
    }

    async fn close(&self, session: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()> {
        let mut closed = self.closed.lock().expect("not poisoned");
        closed.push((session.id(), reason));
        Ok(())
    }

    async fn fork(&self, _opts: servo_agent_sdk::ForkOpts) -> Result<servo_agent_sdk::Forked> {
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
struct Desk {
    host: Arc<Host>,
    shared: Arc<Shared>,
    typed: mpsc::UnboundedSender<io::Result<Input>>,
    signals: Arc<Signals>,
    running: JoinHandle<Result<u8>>,
}

impl Desk {
    fn new() -> Self {
        Self::with(FrontendStart::default())
    }

    fn with(start: FrontendStart) -> Self {
        let host = Arc::new(Host::default());
        let (typed, mut keys) = mpsc::unbounded_channel();
        let mut app = blank(&start, Keymap::default(), History::at(None));
        if !app.cwd.is_empty() {
            app.cwd = "~/project".to_owned();
        }
        let signals = Arc::new(Signals::none());
        let shared = Arc::new(Shared::detached_with(
            app,
            FrontendHost::new(Arc::clone(&host) as Arc<dyn Sessions>),
        ));
        let keys = futures::stream::poll_fn(move |cx| keys.poll_recv(cx)).boxed();
        shared.read_with(Keyboard::reading(Some(keys)));
        let _ = host.shared.set(Arc::downgrade(&shared));
        let caps = Capabilities {
            sessions: Arc::clone(&host) as Arc<dyn Sessions>,
            control: Some(Arc::clone(&host) as Arc<dyn SessionControl>),
            surfaces: Some(Arc::clone(&host) as Arc<dyn SessionSurfaces>),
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

    fn press(&self, code: KeyCode, held: KeyModifiers) {
        let key = Input::Key(KeyEvent::new(code, held));
        self.typed.send(Ok(key)).expect("the surface reads keys");
    }

    fn writes(&self, text: &str) {
        for c in text.chars() {
            self.press(KeyCode::Char(c), KeyModifiers::NONE);
        }
    }

    /// Type `text` and send it.
    fn sends(&self, text: &str) {
        self.writes(text);
        self.press(KeyCode::Enter, KeyModifiers::NONE);
    }

    /// The last frame.
    fn screen(&self) -> String {
        self.shared.drawn().pop().unwrap_or_default()
    }

    /// Wait until `done`, which `what` names.
    async fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
        for _ in 0..4000 {
            if done(self) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        panic!("never {what}; the screen:\n{}", self.screen());
    }

    async fn shows(&self, text: &str) {
        self.until(text, |desk| desk.screen().contains(text)).await;
    }

    /// The session is up in place of the opening.
    async fn ready(&self) {
        self.until("ready", |desk| desk.shared.is_attached()).await;
    }

    async fn draft_is(&self, text: &str) {
        self.until(text, |desk| desk.shared.app().input.text() == text)
            .await;
    }

    async fn ends(self) -> Result<u8> {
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
    let start = FrontendStart::default().with_resume(Some(servo_agent_sdk::ResumeTarget::Latest));
    let desk = Desk::with(start);
    desk.until("drawn", |desk| !desk.screen().is_empty()).await;
    assert_eq!(desk.shared.app().cwd, "");
    assert_eq!(desk.shared.app().branch, None);

    desk.host.goes_on();
    desk.ready().await;
    assert_ne!(desk.shared.app().cwd, "");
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
        desk.host.took().len() + desk.shared.app().queued.len() > 1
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

/// Files are the workspace's, and so is what a slash means: neither is known before the
/// session, so nothing is read or looked up before then.
#[tokio::test(start_paused = true)]
async fn a_held_line_takes_its_files_from_the_session_and_pasted_text_stays_text() {
    let workspace = tempfile::tempdir().expect("a workspace");
    std::fs::write(workspace.path().join("a.txt"), "alpha").expect("write");
    let desk = Desk::new();
    *desk.host.session().log.lock().expect("not poisoned") =
        vec![created(&workspace.path().display().to_string())];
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
    assert!(
        took[0].starts_with("read @a.txt") && took[0].contains("alpha"),
        "{took:?}"
    );
    assert_eq!(took[1], "/x", "it was pasted, so it runs nothing");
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
    desk.shows("Opening the session").await;
    desk.host.open.comes_to(Ok(()));
    desk.until("ready and quiet", |desk| {
        desk.shared.is_attached() && !desk.screen().contains("Opening the session")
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

const KEPT: &str = "1 command was not run and is in input history; Up brings it back";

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
    desk.shows(KEPT).await;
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
    assert!(!desk.screen().contains(KEPT), "{}", desk.screen());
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
    desk.shows(KEPT).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(desk.host.took().is_empty(), "{:?}", desk.host.took());
    assert_eq!(desk.shared.app().history.entries(), ["!make"]);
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
/// another command, or from before the command ran, says no such thing.
#[tokio::test(start_paused = true)]
async fn what_waits_behind_a_command_that_does_its_work_is_sent() {
    for (command, warned_before) in [
        (entry(Quiet("nightly")), false),
        (entry(Nightly(Goes::Through, true)), true),
        (entry(Nightly(Goes::Fails, false)), false),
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
        assert!(host.took().is_empty());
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
    assert_eq!(host.closed(), [EndReason::Interrupted]);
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
    assert_eq!(host.closed(), [EndReason::Error], "it is not left open");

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
    let asked = tokio::spawn(async move { answered.await.unwrap_or(false) });
    shared.read_with(Keyboard::asked(asked, keys.boxed()));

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
#[tokio::test]
async fn keys_typed_before_the_terminal_answered_grant_nothing() {
    let mut desk = Desk::new();
    let (answer, answered) = oneshot::channel::<bool>();
    let (typed, mut keys) = mpsc::unbounded_channel();
    let keys = futures::stream::poll_fn(move |cx| keys.poll_recv(cx)).boxed();
    let asked = tokio::spawn(async move { answered.await.unwrap_or(false) });
    desk.shared.read_with(Keyboard::asked(asked, keys));
    desk.typed = typed;
    desk.host.startup.comes_to(Ok(question()));
    desk.shows("Trust this project?").await;
    desk.press(KeyCode::Down, KeyModifiers::NONE);
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.writes("x");

    tokio::time::sleep(SETTLE + Duration::from_millis(100)).await;
    answer.send(false).expect("it is waited for");
    // Keys are read in order, so the last one says the others were.
    desk.draft_is("x").await;
    assert!(!desk.host.answered.asked(), "nothing was granted");
    assert_eq!(desk.shared.app().startup_pick, None);

    // Typed at the question, the same keys answer it.
    tokio::time::sleep(SETTLE + Duration::from_millis(100)).await;
    desk.press(KeyCode::Down, KeyModifiers::NONE);
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.until("answered", |desk| desk.host.answered.asked())
        .await;
    assert_eq!(*desk.host.agreed.lock().expect("not poisoned"), [true]);
}

/// The event a session working in `cwd` begins with.
fn created(cwd: &str) -> Event {
    event(
        1,
        CommittedPayload::SessionCreated {
            schema_version: servo_agent_sdk::EVENT_SCHEMA_VERSION,
            session_id: SessionId::new("tree"),
            parent_id: None,
            depth: 0,
            cwd: cwd.to_owned(),
            model: "m".to_owned(),
            provider: "p".to_owned(),
            api: "chat_completions".to_owned(),
            executor: "host".to_owned(),
            servo_version: "0.0.0".to_owned(),
            plugins: Vec::new(),
            system_prompt_sha256: servo_agent_sdk::Sha256Hex::new("0".repeat(64)),
            system_prompt_blob: servo_agent_sdk::BlobRef::new(""),
            reasoning_effort: None,
            forked_from: None,
        },
    )
}
