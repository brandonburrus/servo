//! The surface somebody is typing at while its host is stuck.

use std::io;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use crossterm::event::{
    Event as Input, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use futures::StreamExt;
use servo_agent_plugin_sdk::{
    CommittedPayload, Escalation, FrontendHost, FrontendStart, GrantRequest, Result,
    SessionControl, SessionLibrary, SessionSurfaces, Sessions, ShownWidget, WidgetPiece,
    WidgetPlace, WidgetPress,
};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::command::commands;
use super::host::{Call, Gates, SlowConfig, SlowHost, SlowSession};
use crate::app::clicking::tests::{left, place};
use crate::app::permission::tests::{command, manual, settle};
use crate::frontend::{Capabilities, TICK, show};
use crate::history::History;
use crate::keymap::Keymap;
use crate::opening::blank;
use crate::opening::tests::a_millisecond;
use crate::queue::fake::FakeQueue;
use crate::surface::{Shared, Signals};
use crate::terminal::Keyboard;

/// What is typed while something is stuck: letters no box, list or command takes for its
/// own.
pub(super) const TYPED: &str = "still here";

/// How long the surface has to show that it goes on. It is shorter than any wait the
/// surface bounds by itself, the shortest being a quarter of a second, so a wait that is
/// only short is caught as well.
const WINDOW: Duration = TICK.saturating_mul(4);

/// The frames that have to come in [`WINDOW`], one of its passes being the key's own.
const FRAMES: usize = 3;

/// How long anything else may take on the surface's clock.
const PATIENCE: Duration = Duration::from_secs(10);

/// How often a test looks whether something is there.
const STEP: Duration = Duration::from_millis(1);

/// How long a test on real threads waits before it says that something never comes. It is
/// only waited out by one that fails.
const REAL: Duration = Duration::from_secs(20);

/// A surface in use, and the host it is over.
pub(super) struct Desk {
    pub(super) host: Arc<SlowHost>,
    pub(super) gates: Arc<Gates>,
    pub(super) shared: Arc<Shared>,
    typed: mpsc::UnboundedSender<io::Result<Input>>,
    running: JoinHandle<Result<u8>>,
    clock: Clock,
}

/// What time a test goes by.
enum Clock {
    /// It is moved by [`a_millisecond`].
    Paused,
    Real,
}

impl Clock {
    /// Let a [`STEP`] pass.
    async fn step(&self) {
        match self {
            Self::Paused => a_millisecond().await,
            Self::Real => tokio::time::sleep(STEP).await,
        }
    }

    fn window(&self) -> Duration {
        match self {
            Self::Paused => WINDOW,
            Self::Real => REAL,
        }
    }

    fn patience(&self) -> Duration {
        match self {
            Self::Paused => PATIENCE,
            Self::Real => REAL,
        }
    }
}

impl Drop for Desk {
    /// A runtime waits for its threads to end, so a test that failed with one of them
    /// blocked would never say so.
    fn drop(&mut self) {
        self.gates.let_all_go();
    }
}

impl Desk {
    /// A surface with a session on it and nothing held yet.
    pub(super) async fn open() -> Self {
        Self::opening().opened().await
    }

    /// The same on a runtime with threads, whose clock is the real one.
    pub(super) async fn on_threads() -> Self {
        Self::start(Clock::Real).opened().await
    }

    /// A surface whose first session has still to come: its [`Call::Open`] is held.
    pub(super) fn opening() -> Self {
        Self::start(Clock::Paused)
    }

    /// Let the first session come up.
    pub(super) async fn opened(self) -> Self {
        self.gates.let_go(Call::Open);
        self.until("a session on screen", |desk| desk.shared.is_attached())
            .await;
        self
    }

    /// The same for a session that says nothing of the commands it runs.
    pub(super) async fn opened_without_a_word_of_commands(self) -> Self {
        self.gates.hold(Call::Shell);
        let desk = self.opened().await;
        *desk.session().tree.exits.lock().expect("not poisoned") = None;
        desk.gates.let_go(Call::Shell);
        desk
    }

    fn start(clock: Clock) -> Self {
        let gates = Arc::new(Gates::default());
        gates.hold(Call::Open);
        let host = Arc::new(SlowHost::new(Arc::clone(&gates), commands(&gates)));
        let (typed, mut keys) = mpsc::unbounded_channel();
        let mut start = FrontendStart::default();
        start.presentation = super::host::shows_the_mode();
        let shared = Arc::new(Shared::detached_with(
            blank(&start, Keymap::default(), History::at(None)),
            FrontendHost::new(Arc::clone(&host) as Arc<dyn Sessions>)
                .with_control(Arc::clone(&host) as Arc<dyn SessionControl>)
                .with_surfaces(Arc::clone(&host) as Arc<dyn SessionSurfaces>)
                .with_library(Arc::clone(&host) as Arc<dyn SessionLibrary>)
                .with_config(Arc::new(SlowConfig(Arc::clone(&gates)))),
        ));
        let keys = futures::stream::poll_fn(move |cx| keys.poll_recv(cx)).boxed();
        shared.read_with(Keyboard::reading(Some(keys)));
        let caps = Capabilities {
            sessions: Arc::clone(&host) as Arc<dyn Sessions>,
            control: Some(Arc::clone(&host) as Arc<dyn SessionControl>),
            surfaces: Some(Arc::clone(&host) as Arc<dyn SessionSurfaces>),
            providers: None,
        };
        let running = tokio::spawn(show(
            Arc::clone(&shared),
            caps,
            start,
            Vec::new(),
            Arc::new(Signals::none()),
        ));
        Self {
            host,
            gates,
            shared,
            typed,
            running,
            clock,
        }
    }

    /// The same surface, with a prompt sent and the turn for it running.
    pub(super) async fn in_a_turn() -> Self {
        let desk = Self::open().await;
        desk.sends("fix it");
        desk.until("a turn", |desk| desk.host.did() == ["send fix it"])
            .await;
        desk
    }

    /// A surface with a `call` out that does not come back, made the way a person makes
    /// it.
    pub(super) async fn stuck_on(call: Call) -> Self {
        let desk = match call {
            Call::Steer
            | Call::Queue
            | Call::Interrupt
            | Call::Approval
            | Call::Question
            | Call::Permission
            | Call::ConfigWrite => Self::in_a_turn().await,
            _ => Self::open().await,
        };
        desk.gates.hold(call);
        match call {
            Call::Send | Call::Place => desk.sends("fix it"),
            Call::Steer => desk.sends("use tabs"),
            Call::Queue => {
                let tree = Arc::clone(&desk.session().tree);
                *tree.queue.lock().expect("not poisoned") = Some(FakeQueue::default());
                tree.hears_from_elsewhere("then this".into());
                desk.shows("then this").await;
                desk.chord(KeyModifiers::ALT, KeyCode::Up);
            }
            Call::Interrupt => desk.press(KeyCode::Esc),
            Call::Shell => desk.sends("!make all"),
            Call::Approval => {
                desk.commits(CommittedPayload::ApprovalRequested {
                    approval_id: "apr_1".into(),
                    call_id: "call_1".into(),
                    detail: Escalation::new(Some(1), Vec::new(), None),
                });
                desk.until("the box", |desk| desk.shared.app().approval.is_some())
                    .await;
                desk.press(KeyCode::Esc);
            }
            Call::Question => {
                desk.commits(CommittedPayload::QuestionRequested {
                    question_id: "q_1".to_owned().into(),
                    call_id: "call_1".into(),
                    question: "Which port?".to_owned(),
                    title: None,
                    choices: Vec::new(),
                    multiple: false,
                    allow_blank: false,
                    own_words: false,
                    look: servo_agent_plugin_sdk::QuestionLook::default(),
                    page: None,
                    agent: None,
                    steps: Vec::new(),
                    later: false,
                });
                desk.shows("Which port?").await;
                desk.shared.app().read_the_box();
                desk.sends("8080");
            }
            Call::Permission => {
                desk.asks_permission().await;
                desk.press(KeyCode::Esc);
            }
            Call::Grant => {
                desk.commits(CommittedPayload::GrantRequested {
                    grant_id: "grant_1".into(),
                    call_id: None,
                    request: GrantRequest::listen(vec![5173], "npm run dev"),
                    agent: None,
                });
                desk.shows("Let this job listen on port 5173?").await;
                desk.press(KeyCode::Esc);
            }
            Call::ConfigWrite => {
                desk.asks_permission().await;
                for _ in 0..3 {
                    desk.press(KeyCode::Down);
                }
                desk.press(KeyCode::Enter);
                desk.shows("Always allow").await;
                settle(&mut desk.shared.app());
                desk.press(KeyCode::Enter);
            }
            Call::PermissionMode => desk.chord(KeyModifiers::CONTROL, KeyCode::Char('p')),
            Call::StopJobs => {
                desk.session().tree.jobs.store(2, Ordering::SeqCst);
                desk.until("the jobs", |desk| desk.shared.app().background_jobs == 2)
                    .await;
                desk.press(KeyCode::Esc);
                desk.shows("Stop background jobs?").await;
                desk.shared.app().read_the_box();
                desk.press(KeyCode::Enter);
            }
            Call::Widget => {
                let button = WidgetPiece::Button {
                    label: "Look again".to_owned(),
                    does: WidgetPress::Press {
                        id: "again".to_owned(),
                    },
                };
                let shown = ShownWidget::new("staging", WidgetPlace::Top);
                let shown = shown.with_line(vec![vec![button]]);
                *desk.session().widgets.lock().expect("not poisoned") = vec![shown];
                desk.shows("Look again").await;
                let screen = desk.screen();
                let rows: Vec<String> = screen.lines().map(str::to_owned).collect();
                let (column, row) = place(&rows, "Look again");
                let press = left(column, row);
                let kind = MouseEventKind::Up(MouseButton::Left);
                let _ = desk.typed.send(Ok(Input::Mouse(press)));
                let _ = desk
                    .typed
                    .send(Ok(Input::Mouse(MouseEvent { kind, ..press })));
            }
            Call::Command => desk.sends("/work"),
            Call::Completions => desk.writes("/work it is "),
            Call::Files => desk.writes("read @"),
            Call::Open | Call::Watch | Call::Permissions | Call::Close => desk.sends("/new"),
            Call::History => panic!("a session with a long log is opened by the test itself"),
            Call::Presentation | Call::Detail => {
                panic!("a call that blocks its thread needs `on_threads`")
            }
            Call::Library | Call::StopSession => panic!("a test opens the list by itself"),
            Call::Reach => panic!("the test itself cuts the connection"),
            Call::Handoff => desk.sends("/handoff"),
            Call::News => panic!("the clock makes this call, and nothing that is typed"),
            // Whoever leaves with nothing on screen going asks the session itself.
            Call::Outcome => {
                desk.chord(KeyModifiers::CONTROL, KeyCode::Char('c'));
                desk.chord(KeyModifiers::CONTROL, KeyCode::Char('c'));
            }
        }
        desk.until_stuck(call).await;
        desk
    }

    /// Have the session ask whether `git push origin main` may run, in a box that has been
    /// up for long enough to take an answer.
    async fn asks_permission(&self) {
        self.commits(CommittedPayload::PermissionRequested {
            permission_id: "perm_1".into(),
            call_id: None,
            line: "git push origin main".to_owned(),
            items: vec![command("git push origin main", "git push", manual()).at(0, 20)],
            unreadable: None,
            rerun: false,
            agent: None,
            shell: None,
            view: None,
        });
        self.shows("git push origin main").await;
        settle(&mut self.shared.app());
    }

    /// The session the surface opened on.
    pub(super) fn session(&self) -> Arc<SlowSession> {
        self.host.session(0)
    }

    /// Have the session commit `payload`.
    pub(super) fn commits(&self, payload: CommittedPayload) {
        self.session().tree.commit(payload);
    }

    pub(super) fn press(&self, code: KeyCode) {
        self.chord(KeyModifiers::NONE, code);
    }

    pub(super) fn chord(&self, held: KeyModifiers, code: KeyCode) {
        let key = Input::Key(KeyEvent::new(code, held));
        // A surface that is gone reads no key, which is what the test then finds.
        let _ = self.typed.send(Ok(key));
    }

    pub(super) fn writes(&self, text: &str) {
        for character in text.chars() {
            self.press(KeyCode::Char(character));
        }
    }

    /// Type `line` and send it.
    pub(super) fn sends(&self, line: &str) {
        self.writes(line);
        self.press(KeyCode::Enter);
    }

    /// The last frame.
    pub(super) fn screen(&self) -> String {
        self.shared.drawn().pop().unwrap_or_default()
    }

    /// How often the last frame says `text`.
    fn says(&self, text: &str) -> usize {
        self.screen().matches(text).count()
    }

    async fn comes(&self, patience: Duration, done: impl Fn(&Self) -> bool) -> bool {
        let waiting = async {
            while !done(self) {
                self.clock.step().await;
            }
        };
        tokio::time::timeout(patience, waiting).await.is_ok()
    }

    /// Wait for `what`, which is there once `done`.
    pub(super) async fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
        assert!(
            self.comes(self.clock.patience(), done).await,
            "there was never {what}; the screen:\n{}",
            self.screen()
        );
    }

    pub(super) async fn shows(&self, text: &str) {
        self.until(&format!("{text:?} on screen"), |desk| desk.says(text) > 0)
            .await;
    }

    /// Wait until `call` is out.
    pub(super) async fn until_stuck(&self, call: Call) {
        self.until(&format!("{call:?} asked for"), |desk| {
            desk.gates.made(call) > 0
        })
        .await;
    }

    /// Wait until `call` is out, and hold the surface to the rule while it is.
    pub(super) async fn stays_up_during(&self, call: Call) {
        self.until_stuck(call).await;
        self.stays_up(&format!("a stuck {call:?}")).await;
    }

    /// Hold the surface to the rule while `stuck` is: frames go on, and a line that is
    /// typed shows.
    pub(super) async fn stays_up(&self, stuck: &str) {
        let before = self.shared.drawn().len();
        self.writes(TYPED);
        self.comes(self.clock.window(), |desk| {
            desk.shared.drawn().len() >= before + FRAMES && desk.says(TYPED) > 0
        })
        .await;
        let frames = self.shared.drawn().len() - before;
        let shown = self.says(TYPED) > 0;
        assert!(
            frames >= FRAMES && shown,
            "{stuck} holds the surface: {frames} frames came and what was typed {}; the \
             screen:\n{}",
            if shown { "shows" } else { "does not show" },
            self.screen()
        );
    }

    /// Give anything that would land a second time the time to.
    pub(super) async fn settles(&self) {
        self.comes(TICK * 30, |_| false).await;
    }

    /// Wait for `text`, and see that it is said once.
    pub(super) async fn says_once(&self, text: &str) {
        self.shows(text).await;
        self.settles().await;
        assert_eq!(self.says(text), 1, "{text:?} in\n{}", self.screen());
    }

    /// Wait for `text`, and see that it is said once and that what was typed is still in
    /// the prompt.
    pub(super) async fn lands_once(&self, text: &str) {
        self.says_once(text).await;
        self.keeps_what_was_typed();
    }

    /// Wait until `did` is what went through, and see that nothing goes through again.
    pub(super) async fn does_once(&self, did: &[&str]) {
        self.until(&format!("{did:?}"), |desk| desk.host.did() == did)
            .await;
        self.settles().await;
        assert_eq!(self.host.did(), did);
        self.keeps_what_was_typed();
    }

    pub(super) fn keeps_what_was_typed(&self) {
        assert_eq!(self.shared.app().input.text(), TYPED);
    }

    /// Wait for the surface to end by itself, and give what the process exits with.
    pub(super) async fn ends(mut self) -> u8 {
        self.until("an end", Self::has_ended).await;
        (&mut self.running)
            .await
            .expect("it does not panic")
            .expect("it does not fail")
    }

    pub(super) fn has_ended(&self) -> bool {
        self.running.is_finished()
    }

    /// End the surface where it stands, as nothing in it could.
    pub(super) fn breaks_down(&self) {
        self.running.abort();
    }
}
