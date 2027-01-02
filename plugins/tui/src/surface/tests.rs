use async_trait::async_trait;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use futures::FutureExt as _;

use super::*;
use crate::frontend::panicked;
use crate::history::History;
use servo_agent_plugin_sdk::{
    Browser, BrowserCell, BrowserRow, BrowserSource, BrowserView, CommandActivity, PageAct,
    PageAction, PageAnswer, PageChoice, PageCode, PageField, PageKey, PagePart, PageQuestion,
    PageRow, SessionSurfaces, Sessions, Sheet, SlashCommand, SlashCommandOptions,
};

struct Status(Option<&'static str>);

impl StatusContribution for Status {
    fn id(&self) -> &'static str {
        "test"
    }

    fn status(&self) -> Option<String> {
        self.0.map(str::to_owned)
    }
}

#[test]
fn the_first_status_with_a_label_wins_and_reads_as_one_clean_line() {
    let statuses: Vec<Arc<dyn StatusContribution>> = vec![
        Arc::new(Status(None)),
        Arc::new(Status(Some(
            " \n  Waiting for you to unlock the keychain\nmore\n",
        ))),
        Arc::new(Status(Some("Later"))),
    ];
    assert_eq!(
        first_status(&statuses).as_deref(),
        Some("Waiting for you to unlock the keychain")
    );
    assert_eq!(first_status(&[]), None);
    assert_eq!(first_status(&[Arc::new(Status(Some(" \n\t ")))]), None);
    assert_eq!(
        first_status(&[Arc::new(Status(Some("Wait\u{7}ing")))]).as_deref(),
        Some("Waiting")
    );
}

#[test]
fn submitted_turns_come_back_in_the_order_they_were_asked_for_and_only_once() {
    let submitted = Submitted::default();
    submitted.push("first".to_owned());
    submitted.push("second".to_owned());
    assert_eq!(submitted.take(), ["first", "second"]);
    assert!(
        submitted.take().is_empty(),
        "taken turns are not sent twice"
    );
}

#[test]
fn the_line_for_a_submitted_turn_comes_back_once() {
    let submitted = Submitted::default();
    assert_eq!(submitted.take_line(), None);
    submitted.show("/goal x".to_owned());
    assert_eq!(submitted.take_line().as_deref(), Some("/goal x"));
    assert_eq!(submitted.take_line(), None);
}

#[test]
fn nothing_submitted_is_nothing_to_send() {
    assert!(Submitted::default().take().is_empty());
}

/// A keystroke is what the person at the keyboard did, and the terminal reports
/// a great deal they did not: a resize, a focus change, a mouse move and the key
/// going back up all arrive on the same stream.
#[test]
fn only_what_was_typed_is_a_keystroke() {
    let press = |kind| {
        let mut key = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
        key.kind = kind;
        Input::Key(key)
    };
    assert!(typed(&press(KeyEventKind::Press)));
    assert!(typed(&press(KeyEventKind::Repeat)));
    assert!(!typed(&press(KeyEventKind::Release)));
    assert!(typed(&Input::Paste("a".to_owned())));
    assert!(!typed(&Input::Resize(80, 24)));
    assert!(!typed(&Input::FocusGained));
}

/// The queue stamp of an event handed over `ago` from now.
fn queued(ago: Duration) -> u64 {
    u64::try_from(
        (SystemTime::now() - ago)
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_micros(),
    )
    .unwrap()
}

/// The delta clock starts when the session handed the event over, not when
/// the loop got to it: an event that queued behind a command or a slow turn
/// is timed with the wait in it, which is what the spec's target measures.
#[test]
fn a_delta_is_timed_from_the_moment_it_was_handed_over() {
    let mut frames = Frames::new();
    frames.delta(Some(queued(Duration::from_millis(40))));
    let waited = frames
        .frame(Duration::from_micros(5))
        .delta
        .expect("the frame times the delta it drew");
    assert!(
        waited >= Duration::from_millis(40),
        "the wait in the queue is in it: {waited:?}"
    );

    // Nothing said when it was handed over — a replayed event — so the
    // frame has no wait of its own to report and starts from itself.
    frames.delta(None);
    let replayed = frames.frame(Duration::from_micros(5)).delta;
    assert!(
        replayed.is_some_and(|at| at < Duration::from_millis(40)),
        "a replay is timed from the fold: {replayed:?}"
    );
}

/// A burst of deltas before the next frame is timed by the first one it draws,
/// not the last: keeping the newest would let a fast stream report a latency
/// no delta actually saw.
#[test]
fn a_frame_times_the_oldest_delta_it_draws() {
    let mut frames = Frames::new();
    frames.delta(Some(queued(Duration::from_millis(40))));
    frames.delta(Some(queued(Duration::from_millis(2))));
    // A replayed event with no moment of its own cannot make the wait smaller.
    frames.delta(None);
    let waited = frames
        .frame(Duration::from_micros(5))
        .delta
        .expect("the frame times the delta it drew");
    assert!(
        waited >= Duration::from_millis(40),
        "the oldest undrawn delta sets the wait: {waited:?}"
    );
    assert!(
        waited < Duration::from_millis(200),
        "and not a later one or a fresh clock: {waited:?}"
    );

    // The next frame starts its own wait from the delta after the last frame.
    frames.delta(None);
    let next = frames
        .frame(Duration::from_micros(5))
        .delta
        .expect("the next frame times its own delta");
    assert!(
        next < Duration::from_millis(40),
        "the earlier wait was already reported: {next:?}"
    );
}

/// The stamp is wall-clock time, which can step backwards between the queue
/// and the frame: a wait that comes out negative is no wait at all.
#[test]
fn a_delta_stamped_ahead_of_the_clock_waited_no_time() {
    let mut frames = Frames::new();
    frames.delta(Some(queued(Duration::ZERO) + 60_000_000));
    let waited = frames
        .frame(Duration::from_micros(5))
        .delta
        .expect("the frame times the delta it drew");
    assert!(
        waited < Duration::from_millis(40),
        "timed from the fold: {waited:?}"
    );
}

/// A batch of replayed items is timed from the moment it was folded.
#[test]
fn a_folded_batch_is_timed_from_the_fold() {
    let mut frames = Frames::new();
    frames.folded(Instant::now() - Duration::from_millis(40));
    frames.delta(None);
    let waited = frames
        .frame(Duration::from_micros(5))
        .delta
        .expect("the frame times the batch it drew");
    assert!(
        waited >= Duration::from_millis(40),
        "the fold, not the later event: {waited:?}"
    );
}

/// A frame says whether a prompt could be sent when it went up, so a harness can
/// tell the first thing on screen from a surface that is ready for work.
#[test]
fn a_frame_is_ready_from_the_moment_a_session_is_attached() {
    let mut frames = Frames::new();
    assert!(
        !frames.frame(Duration::ZERO).ready,
        "the startup question has no session to send to"
    );

    frames.attached();
    assert!(frames.frame(Duration::ZERO).ready);
    assert!(
        frames.frame(Duration::ZERO).ready,
        "it does not take a frame to use it up, as it does a key"
    );
}

/// A key read while nothing can be sent is still timed, and does not make its
/// frame a ready one.
#[test]
fn a_key_before_the_session_does_not_make_its_frame_ready() {
    let mut frames = Frames::new();
    frames.input();
    let frame = frames.frame(Duration::ZERO);
    assert!(frame.input.is_some());
    assert!(!frame.ready);
}

/// The completion list walks the same canonical order as `/help`: sessions,
/// models, daily drivers, security, then configuration and updates.
#[test]
fn completion_offers_the_commands_in_the_canonical_order() {
    let names: Vec<String> = candidates(&crate::commands::testing::shipped())
        .into_iter()
        .map(|candidate| candidate.name)
        .collect();
    assert_eq!(
        names,
        [
            "new",
            "sessions",
            "fork",
            "handoff",
            "rename",
            "copy",
            "model",
            "effort",
            "diff",
            "cost",
            "usage",
            "plugin",
            "permissions",
            "sandbox",
            "inspect",
            "storage",
            "theme",
            "keybinds",
            "config",
            "import",
            "update",
            "changelog",
            "reload",
            "help",
            "detach",
            "quit",
        ]
    );
}

struct Kinded {
    name: &'static str,
}

#[async_trait]
impl SlashCommand for Kinded {
    fn name(&self) -> &str {
        self.name
    }

    fn summary(&self) -> &str {
        "a command"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    async fn run(
        &self,
        _args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        Ok(())
    }
}

struct Long;

#[async_trait]
impl SlashCommand for Long {
    fn name(&self) -> &str {
        "long"
    }

    fn summary(&self) -> &str {
        "This skill should be used when analyzing, aggregating, summarizing, or plotting data in any format at all"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    async fn run(
        &self,
        _args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        Ok(())
    }
}

/// The list a line opens keeps a command's description to one readable row,
/// cut at a word, while `/help` gets the whole description to fit the terminal.
#[test]
fn the_command_list_cuts_a_long_description_at_a_word() {
    let commands = vec![Arc::new(SlashCommandEntry::ordinary(Arc::new(Long)))];
    let rows = candidates(&commands);
    assert_eq!(
        rows[0].summary,
        "This skill should be used when analyzing, aggregating, summarizing, or plotting…"
    );
}

/// A command of a kind reaches the list with that kind, so completion can
/// tell a skill from an ordinary command without parsing its summary.
#[test]
fn candidates_keep_the_kind_of_a_skill() {
    let commands = vec![
        Arc::new(SlashCommandEntry::ordinary(Arc::new(Kinded {
            name: "help",
        }))),
        Arc::new(SlashCommandEntry::new(
            Arc::new(Kinded { name: "review" }),
            SlashCommandOptions::default().with_kind("Skill"),
        )),
    ];
    let rows = candidates(&commands);
    assert_eq!(rows[0].kind, Kind::Command);
    assert_eq!(rows[1].kind, Kind::Skill);
    assert_eq!(rows[1].summary, "[Skill] a command");
}

/// A session switched to is a fresh `App`, so the completion list is the
/// surface's and not the first app's: a replacement that never came through
/// here offers nothing when a line is typed, which is the field that stopped
/// working after a `/new` or a `/resume` and stayed that way.
#[test]
fn a_replaced_app_is_given_the_completion_list() {
    let commands = crate::commands::builtins();
    let mut bare = App::new("a/model".to_owned(), History::at(None));
    bare.input.replace("/hel");
    assert!(
        bare.list().is_none_or(|menu| menu.rows.is_empty()),
        "a bare app has nothing to offer"
    );

    let ready = adopted(bare, &commands, CommandLevel::Command);
    let menu = ready.list().expect("the app the surface adopts completes");
    let names: Vec<&str> = menu.rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["help"], "`/hel` opens the one command it spells");
}

/// The level is the surface's too. An app the surface adopts shows what the
/// surface was started with rather than the default a fresh `App` carries,
/// which is what a `/new` used to reset a configured `tui.bash_verbosity` to.
#[test]
fn a_replaced_app_is_given_the_command_level() {
    let commands = crate::commands::builtins();
    let bare = App::new("a/model".to_owned(), History::at(None));
    assert_eq!(
        bare.commands,
        CommandLevel::default(),
        "a bare app carries the default"
    );
    let ready = adopted(bare, &commands, CommandLevel::Output);
    assert_eq!(ready.commands, CommandLevel::Output);
}

/// The box's size is the terminal's, not a constant: a short terminal gets a
/// short box rather than one drawn off the screen.    /// The box's size is the terminal's, not a constant: a short terminal gets a
/// short box rather than one drawn off the screen.
#[test]
fn a_short_terminal_gets_a_short_box() {
    assert!(picker::room(12) < picker::room(40));
    assert!(picker::room(3) >= 1, "one row is always worth showing");
}

/// A reply that never lands, which the surface would wait on forever if it
/// awaited it.
fn never() -> BoxFuture<'static, Result<String>> {
    Box::pin(std::future::pending())
}

/// Flags that the future holding it was dropped, which is what stops the work
/// behind a reply.
struct Dropped(Arc<std::sync::atomic::AtomicBool>);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// A reply that never lands and says when it is dropped.
fn watched(dropped: &Arc<std::sync::atomic::AtomicBool>) -> BoxFuture<'static, Result<String>> {
    let held = Dropped(Arc::clone(dropped));
    Box::pin(async move {
        let _held = held;
        std::future::pending().await
    })
}

fn was(dropped: &Arc<std::sync::atomic::AtomicBool>) -> bool {
    dropped.load(std::sync::atomic::Ordering::SeqCst)
}

/// A manager that opens nothing: a box is the surface's own, and asks no one.
struct NoSessions;

#[async_trait]
impl Sessions for NoSessions {
    async fn create(
        &self,
        _opts: servo_agent_plugin_sdk::CreateOpts,
    ) -> Result<servo_agent_plugin_sdk::Opened> {
        Err(Error::Other("this manager opens nothing".into()))
    }

    async fn resume(
        &self,
        _opts: servo_agent_plugin_sdk::ResumeOpts,
    ) -> Result<servo_agent_plugin_sdk::Opened> {
        Err(Error::Other("this manager resumes nothing".into()))
    }

    async fn list(
        &self,
        _filter: servo_agent_plugin_sdk::ListFilter,
    ) -> Result<servo_agent_plugin_sdk::Listing> {
        Ok(servo_agent_plugin_sdk::Listing::default())
    }

    async fn close(
        &self,
        _session: Arc<dyn SessionHandle>,
        _reason: servo_agent_plugin_sdk::EndReason,
    ) -> Result<()> {
        Ok(())
    }
    async fn fork(
        &self,
        _opts: servo_agent_plugin_sdk::ForkOpts,
    ) -> Result<servo_agent_plugin_sdk::Forked> {
        Err(Error::Invalid("this manager cannot fork".to_owned()))
    }
}

impl SessionSurfaces for NoSessions {}

fn surface() -> Shared {
    let app = App::new("a/model".to_owned(), History::at(None));
    Shared::detached(app, Arc::new(NoSessions))
}

/// Float a box, failing the test rather than hanging it if the surface waits
/// for a reply that is never coming.
async fn float(shared: &Shared, title: &str, reply: BoxFuture<'static, Result<String>>) {
    tokio::time::timeout(Duration::from_secs(2), shared.aside(title, reply))
        .await
        .expect("the surface did not wait for the reply")
        .expect("floated");
}

/// The command that floated the box returns at once: the surface owns the reply
/// from here, and the loop it was called from has a stream to keep reading.
#[tokio::test]
async fn an_aside_returns_without_waiting_for_the_reply() {
    use futures::FutureExt;

    let shared = surface();
    let returned = shared.aside("btw", never()).now_or_never();

    assert!(matches!(returned, Some(Ok(()))), "it did not wait");
    let app = shared.app();
    let open = app.aside.as_ref().expect("the box is up");
    assert_eq!(open.question, "btw");
    assert_eq!(open.state, crate::aside::State::Pending);
    assert!(app.blocks.is_empty(), "nothing is said in the transcript");
    drop(app);
    assert!(
        shared.take_aside().is_some(),
        "the reply is parked for the loop"
    );
}

/// What is parked is handed over once: the loop that took it owns it.
#[tokio::test]
async fn the_parked_reply_is_handed_over_once() {
    let shared = surface();
    assert!(shared.take_aside().is_none(), "nothing was floated");
    float(&shared, "btw", never()).await;
    assert!(shared.take_aside().is_some());
    assert!(shared.take_aside().is_none(), "it is the loop's now");
}

/// One aside at a time: floating another puts its reply where the first was and
/// drops the first, which is how the work behind it is stopped.
#[tokio::test]
async fn a_second_aside_drops_the_reply_of_the_first() {
    let first = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let second = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let shared = surface();

    float(&shared, "one", watched(&first)).await;
    assert!(!was(&first), "parked, not dropped");
    float(&shared, "two", watched(&second)).await;

    assert!(was(&first), "the replaced reply is dropped");
    assert!(!was(&second));
    assert_eq!(
        shared
            .app()
            .aside
            .as_ref()
            .map(|open| open.question.clone())
            .as_deref(),
        Some("two")
    );
    drop(shared.take_aside());
    assert!(was(&second), "and so is one nobody took");
}

/// A reply that panics is the box's failure, not an unwind through the loop that
/// closes the session.
#[tokio::test]
async fn a_reply_that_panics_is_a_failure_rather_than_an_unwind() {
    let shared = surface();
    float(&shared, "btw", Box::pin(async { panic!("it fell over") })).await;

    let landed = shared.take_aside().expect("parked").await;

    let error = landed.expect_err("a panic is a failure");
    assert!(error.to_string().contains("it fell over"), "{error}");
}

/// A different session is a different surface: the box and what it waits on do
/// not follow the person into it.
#[tokio::test]
async fn a_switched_to_session_has_no_box() {
    let shared = surface();
    float(&shared, "btw", never()).await;

    shared.replace(App::new("b/model".to_owned(), History::at(None)));

    assert!(shared.app().aside.is_none());
}

#[test]
fn a_commands_feedback_is_said_as_a_note_and_not_as_output() {
    let surface = surface();

    surface.notice(NoticeKind::Feedback, "Nothing was changed");
    surface.notice(NoticeKind::new("future"), "for another surface");

    assert!(matches!(
        &surface.app().blocks[..],
        [Block::Note {
            kind: crate::app::NoteKind::Feedback,
            text,
        }] if text == "Nothing was changed"
    ));
}

/// What each of `blocks` says.
fn texts<'a>(blocks: impl IntoIterator<Item = &'a Block>) -> Vec<&'a str> {
    let text = |block: &'a Block| match block {
        Block::User { text, .. } | Block::Output(text) | Block::Note { text, .. } => &**text,
        Block::Warning { message, .. } => message,
        Block::Failure { problem, .. } => problem,
        _ => "something else",
    };
    blocks.into_iter().map(text).collect()
}

/// A command speaks while the session goes on, so what is its own cannot be told by where
/// it stands.
#[test]
fn what_a_command_says_is_told_from_what_is_said_around_it() {
    let shared = surface();
    shared.app().warning("said at the start", "restart");
    shared
        .app()
        .replay([], &[Warning::new("a torn log", "repaired")]);
    shared.app().begin_command(None);
    shared.print("one");
    shared.app().feedback("the session's");
    shared.warn(&Warning::new("two", "try again"));
    shared.progress(NoticeKind::Compaction, "running");
    shared.app().warning("the surface's", "check it");
    shared.notice(NoticeKind::Compaction, "three");
    // Rows above it go, and what is the command's moves up with the rest.
    shared.app().clear_startup_warnings();

    let own = shared.app().take_own();
    assert_eq!(texts(&own), ["one", "two", "three"]);
    assert_eq!(
        texts(&shared.app().blocks),
        ["said at the start", "the session's", "the surface's"]
    );
    assert!(shared.app().take_own().is_empty(), "they went once");
}

/// What the last command said is the transcript's by the time another runs.
#[test]
fn a_command_starts_with_nothing_of_its_own() {
    let shared = surface();
    shared.app().begin_command(None);
    assert!(!shared.app().said_something());
    shared.print("the last one's");
    assert!(shared.app().said_something());
    shared.app().begin_command(None);
    assert!(!shared.app().said_something());
    assert!(shared.app().take_own().is_empty());
    assert_eq!(texts(&shared.app().blocks), ["the last one's"]);
}

/// The line that ran a command loses its mark when that fails, and one the running turn
/// took meanwhile does not.
#[test]
fn a_command_that_fails_marks_its_own_line() {
    let shared = surface();
    let mut app = shared.app();
    app.slashed("/model x");
    app.push_block(Block::User {
        text: "steered into the turn".to_owned(),
        ran: true,
        files: Vec::new(),
        attachments: Vec::new(),
        marks: Vec::new(),
        agents: Vec::new(),
    });
    app.command_failed("there is no x", "name another");

    let ran = |at: usize| matches!(app.blocks[at], Block::User { ran: true, .. });
    assert_eq!((ran(0), ran(1)), (false, true));
    assert_eq!(texts(&app.take_own()), ["there is no x"]);
}

/// A command waiting on a typed answer is waiting on the person, so the surface
/// stops saying it is working, and says it again however the wait ends.
#[tokio::test]
async fn a_typed_question_is_not_reported_as_work() {
    use futures::FutureExt;

    let shared = surface();
    shared.app().activity = Some("Running /worktree".to_owned());
    let working = || {
        shared.draw().expect("drawn");
        let drawn = shared.drawn();
        drawn[drawn.len() - 1].contains("Running /worktree")
    };
    assert!(working());
    {
        let mut asked = std::pin::pin!(shared.ask("Remove it?"));
        assert!(asked.as_mut().now_or_never().is_none(), "nothing is typed");
        assert!(!working());
    }
    assert!(working(), "the command is over with its question");
}

/// The rule is one for every box: a key that waited to be read was typed at whatever was
/// on screen then, and neither marks nor takes anything in a box that came up since.
#[tokio::test]
async fn keys_that_waited_to_be_read_move_nothing_in_an_approval_or_the_question_about_leaving() {
    use futures::StreamExt;

    let approving = surface();
    approving.app().apply(StreamItem::Event {
        event: Box::new(crate::agents::fake::event(
            1,
            servo_agent_plugin_sdk::CommittedPayload::ApprovalRequested {
                approval_id: servo_agent_plugin_sdk::ApprovalId::from("apr_1"),
                call_id: "call_1".into(),
                detail: servo_agent_plugin_sdk::Escalation::new(Some(1), Vec::new(), None),
            },
        )),
        queued_at_unix_us: None,
    });
    let leaving = surface();
    leaving.app().leaving = Some(crate::leaving::Leaving::new(crate::leaving::Going {
        turns: 1,
        ..Default::default()
    }));

    let mut waiting = Vec::new();
    for shared in [approving, leaving] {
        shared.draw().expect("drawn");
        let (answer, answered) = tokio::sync::oneshot::channel::<bool>();
        let keys = [KeyCode::Down, KeyCode::Enter]
            .map(|code| Ok(Input::Key(KeyEvent::new(code, KeyModifiers::NONE))));
        let keys = futures::stream::iter(keys).chain(futures::stream::pending());
        shared.read_with(Keyboard::asked(answered, keys.boxed()));
        waiting.push((shared, answer));
    }
    tokio::time::sleep(crate::app::SETTLE + Duration::from_millis(100)).await;

    for (shared, answer) in waiting {
        answer.send(false).expect("it is waited for");
        for _ in 0..2 {
            let Some(Input::Key(key)) = shared.next_key().await else {
                panic!("the key was kept");
            };
            let action = shared.app().key(key);
            assert_eq!(action, crate::app::Action::None);
            shared.draw().expect("drawn");
        }
        let app = shared.app();
        assert!(!app.quit, "nothing was ended");
        let picks = (
            app.approval.as_ref().map(|approval| approval.pick),
            app.leaving.as_ref().map(|leaving| leaving.pick),
        );
        assert!(
            matches!(picks, (Some(0), None) | (None, Some(0))),
            "the box is up with its first row marked: {picks:?}"
        );
    }
}

impl Shared {
    /// Whether a command has opened a session that is still to be shown.
    pub(crate) fn has_switch(&self) -> bool {
        self.switched.lock().expect("not poisoned").is_some()
    }

    /// Keep what a frame showed, before the links are written into it.
    pub(super) fn record(&self, buffer: &ratatui::buffer::Buffer) {
        let width = usize::from(buffer.area.width).max(1);
        let rows = buffer.content.chunks(width).map(|row| {
            let row: String = row.iter().map(ratatui::buffer::Cell::symbol).collect();
            row.trim_end().to_owned()
        });
        self.drawn
            .lock()
            .expect("the record is not poisoned")
            .push(rows.collect::<Vec<_>>().join("\n"));
    }

    /// Every frame drawn so far.
    pub(crate) fn drawn(&self) -> Vec<String> {
        self.drawn
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    /// Read `keyboard` in place of a terminal's.
    pub(crate) fn read_with(&self, keyboard: Keyboard) {
        *self.keys() = keyboard;
    }

    /// Whether the terminal was given back and nothing has been drawn since.
    pub(crate) fn gone(&self) -> bool {
        self.drawn().last().is_some_and(String::is_empty)
    }

    /// Whether the next frame is one a prompt goes from at once.
    pub(crate) fn is_attached(&self) -> bool {
        self.frames().ready
    }
}

/// What `asks` comes to when the person at it types `codes`, once they have read what it
/// put up.
async fn answered<T>(shared: &Shared, codes: &[KeyCode], asks: impl Future<Output = T>) -> T {
    let types = async {
        for code in codes {
            shared.draw().expect("drawn");
            shared.app().read_the_box();
            shared.app().key(KeyEvent::new(*code, KeyModifiers::NONE));
        }
    };
    // What asks is looked at first, so its box is up by the first key.
    tokio::join!(biased; asks, types).0
}

/// A surface where `text` is being written, with the cursor before its last character.
fn writing(text: &str) -> Shared {
    let shared = surface();
    {
        let mut app = shared.app();
        app.input.insert(text);
        app.input.left();
    }
    shared
}

/// What is being written, with the cursor in it.
fn written(shared: &Shared) -> String {
    let app = shared.app();
    let (before, after) = app.input.text().split_at(app.input.cursor());
    format!("{before}|{after}")
}

/// Another session is shown to the same person: the line they are writing, where they are
/// in it and in the history, and what they sent that has not gone are all still theirs.
#[test]
fn another_session_takes_over_what_the_person_was_writing() {
    let shared = surface();
    let lines = "a line\n".repeat(20);
    {
        let mut app = shared.app();
        app.history.push("earlier").ok();
        app.input.insert("fix it");
        app.input.paste(&lines);
        app.key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.input.text(), "earlier");
        app.waiting.push(crate::held::Line {
            draft: crate::input::Draft {
                text: "held".to_owned(),
                ..crate::input::Draft::default()
            },
            alternate: false,
        });
    }

    shared.replace(App::new("b/model".to_owned(), History::at(None)));

    let mut app = shared.app();
    assert_eq!(app.model, "b/model");
    assert_eq!(app.waiting.texts().collect::<Vec<_>>(), ["held"]);
    assert_eq!(app.input.text(), "earlier");
    app.key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(
        app.input.draft().text,
        format!("fix it{lines}"),
        "the walk goes on"
    );
    assert!(!app.input.typed_at(6), "and knows what was pasted");
}

/// A project can set how much of a command is shown, which is only known once it is
/// settled: every app after that shows it.
#[test]
fn the_command_level_of_the_project_is_the_next_apps() {
    let shared = surface();
    shared.set_level(CommandLevel::Output);
    shared.replace(App::new("b/model".to_owned(), History::at(None)));
    assert_eq!(shared.app().commands, CommandLevel::Output);
}

/// A command that was held runs while the next line is being written, and what it asks is
/// not an end to that line.
#[tokio::test]
async fn a_command_that_asks_something_gives_the_draft_back() {
    let shared = writing("draft");

    let rows = ["one", "two"].map(PickItem::new);
    let picked = answered(
        &shared,
        &[KeyCode::Down, KeyCode::Enter],
        shared.pick("Which", rows.to_vec()),
    );
    assert_eq!(picked.await, Ok(Some(1)));
    assert_eq!(written(&shared), "draf|t", "after a picker");

    let yes = [KeyCode::Char('y'), KeyCode::Enter];
    let asked = answered(&shared, &yes, shared.ask("Sure?")).await;
    assert_eq!(asked, Ok("y".to_owned()));
    assert_eq!(written(&shared), "draf|t", "after an answer");

    let no = [KeyCode::Char('y'), KeyCode::Esc];
    let asked = answered(&shared, &no, shared.ask("Sure?")).await;
    assert_eq!(asked, Ok(String::new()));
    assert_eq!(written(&shared), "draf|t", "after no answer");

    answered(
        &shared,
        &[KeyCode::Esc],
        shared.page(Page::text("Title", "words")),
    )
    .await
    .expect("shown");
    assert_eq!(written(&shared), "draf|t", "after a page");

    answered(
        &shared,
        &[KeyCode::Char('q'), KeyCode::Esc, KeyCode::Esc],
        shared.keybinds(""),
    )
    .await;
    assert_eq!(written(&shared), "draf|t", "after the keybindings screen");
}

/// The code behind a row is the command's, so the command fails and not the surface.
#[tokio::test]
async fn a_row_that_cannot_be_read_fails_the_command_that_shows_it() {
    let shared = writing("draft");
    let row = PageRow::new(["one"]).with_detail_lazy(|| panic!("no such record"));
    let page = shared.page(Page::table("Title", ["Row"], vec![row]));
    let shown = answered(&shared, &[KeyCode::Enter], page);
    let failed = std::panic::AssertUnwindSafe(shown).catch_unwind().await;
    let panic = failed.expect_err("the command does not go on");
    assert_eq!(panicked(&*panic), "no such record");
    assert!(shared.app().shown().is_none());
    assert_eq!(written(&shared), "draf|t");
}

/// A page of one row that can be changed.
fn changeable() -> Page {
    struct Says;
    impl BrowserSource for Says {
        fn read(&self, _row: usize, _sheet: Sheet) -> Vec<PagePart> {
            vec![PagePart::text("what it is")]
        }
        fn find(&self, _text: &str) -> Vec<usize> {
            Vec::new()
        }
    }
    let row = BrowserRow::new("make", BrowserCell::default(), vec![0]).with_id("make".to_owned());
    let actions = vec![
        PageAction::new("change", Some(PageKey::Letter('x')), "Change"),
        PageAction::new("quiet", None, "Silence"),
    ];
    let view = vec![BrowserView::new("All", Vec::new())];
    let rows = vec![row.with_actions(actions)];
    Page::browser("Rules", Browser::new(view, Vec::new(), rows), Says)
}

/// The screen as the person sees it now.
fn sees(shared: &Shared) -> String {
    shared.draw().expect("drawn");
    shared.drawn().pop().expect("a frame")
}

fn presses(shared: &Shared, modifiers: KeyModifiers, code: KeyCode) {
    shared.draw().expect("drawn");
    shared.app().read_the_box();
    shared.app().key(KeyEvent::new(code, modifiers));
}

fn press(shared: &Shared, code: KeyCode) {
    presses(shared, KeyModifiers::NONE, code);
}

/// The command hears one act at a time, asks about it on the page, and shows what came of
/// it. The line the person was writing is there again once the page is closed.
#[tokio::test]
async fn a_command_acts_on_the_page_it_has_up() {
    let shared = writing("draft");
    let page = shared.open_page(changeable()).await.expect("it opens");
    assert!(sees(&shared).contains("x Change"));
    press(&shared, KeyCode::Char('x'));
    press(&shared, KeyCode::Char('x'));
    let act = page.next().await.expect("an act");
    assert_eq!(act, PageAct::new("change", vec!["make".to_owned()]));

    let ask = |title: &str| {
        let choices = vec![PageChoice::new("Yes"), PageChoice::new("No")];
        page.ask(PageQuestion::new(title).with_choices(choices))
    };
    let chosen = answered(&shared, &[KeyCode::Down, KeyCode::Enter], ask("Sure?"));
    assert_eq!(chosen.await, Some(PageAnswer::Chosen(1)));
    let seen = sees(&shared);
    assert!(
        seen.contains("Sure?"),
        "it is there until the command goes on"
    );
    let back = answered(&shared, &[KeyCode::Esc], ask("Really?"));
    assert_eq!(back.await, None);

    page.say("Saved it");
    page.show(Page::text("After", "all is well"));
    page.show(changeable());
    page.say("Saved it");
    {
        let mut next = std::pin::pin!(page.next());
        assert!(next.as_mut().now_or_never().is_none(), "one act at a time");
        let seen = sees(&shared);
        assert!(
            !seen.contains("Really?") && seen.contains("Saved it"),
            "{seen}"
        );
        press(&shared, KeyCode::Char('x'));
        // The wait is dropped, and what was done meanwhile is not.
    }
    assert_eq!(
        page.next().await.map(|act| act.action),
        Some("change".into())
    );

    let mut next = std::pin::pin!(page.next());
    assert!(next.as_mut().now_or_never().is_none());
    press(&shared, KeyCode::Esc);
    assert_eq!(next.await, None, "they closed it");
    assert_eq!(page.next().await, None);
    assert_eq!(page.ask(PageQuestion::new("Still?")).await, None);
    assert_eq!(written(&shared), "draf|t");
}

/// A page that is only there to ask on leaves the conversation on screen, and a code on it is
/// copied without a key.
#[tokio::test]
async fn a_bare_page_shows_what_is_asked_over_the_conversation() {
    let shared = writing("draft");
    let page = shared
        .open_page(Page::to_ask_on("GitHub"))
        .await
        .expect("it opens");
    let url = "https://github.com/login/device".to_owned();
    let question = PageQuestion::new("Sign in")
        .with_code(Some(PageCode::new("WDJB-MJHT")))
        .with_choices(vec![PageChoice::new("Open").with_opens(Some(url))]);
    let mut asks = Box::pin(page.ask(question));
    assert!(asks.as_mut().now_or_never().is_none());
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    let seen = sees(&shared);
    assert!(seen.contains("Copied to your clipboard"), "{seen}");
    assert!(seen.contains("draft"), "the rest is there: {seen}");
    press(&shared, KeyCode::Enter);
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    let seen = sees(&shared);
    assert!(seen.contains("a test opens nothing"), "{seen}");
    assert!(asks.as_mut().now_or_never().is_none(), "it still waits");
    press(&shared, KeyCode::Esc);
    assert_eq!(asks.await, None);
}

/// A text of more than one line goes to the person's editor, which only the loop can open,
/// and why there is nothing from it is said on the page.
#[tokio::test]
async fn a_text_of_many_lines_is_edited_in_the_editor() {
    let shared = writing("draft");
    let page = shared.open_page(changeable()).await.expect("it opens");
    let ask = |text: &str| {
        let field = PageField::new(text).with_lines(true);
        page.ask(PageQuestion::new("Edit it").with_field(Some(field)))
    };
    let edits = async |saved: std::result::Result<String, String>| {
        let asked = shared.edit_asked().await;
        assert_eq!(asked.text, "one\ntwo");
        asked.answer.send(saved).expect("the page waits");
    };
    let (answer, ()) = tokio::join!(ask("one\ntwo"), edits(Ok("three\n".to_owned())));
    assert_eq!(answer, Some(PageAnswer::Typed("three\n".to_owned())));
    let (answer, ()) = tokio::join!(ask("one\ntwo"), edits(Err("vi was killed".to_owned())));
    assert_eq!(answer, None);
    assert!(sees(&shared).contains("vi was killed"));
}

/// Everything that can be done to the row is in one list, also what has no key.
#[tokio::test]
async fn every_action_is_in_the_list_of_them() {
    let shared = writing("draft");
    let page = shared.open_page(changeable()).await.expect("it opens");
    presses(&shared, KeyModifiers::CONTROL, KeyCode::Char('k'));
    assert!(sees(&shared).contains("Silence"));
    press(&shared, KeyCode::Down);
    press(&shared, KeyCode::Enter);
    let act = page.next().await.expect("an act");
    assert_eq!(act.action, "quiet");
    presses(&shared, KeyModifiers::CONTROL, KeyCode::Char('k'));
    assert!(!sees(&shared).contains("Silence"), "the command is at it");
    drop(page);
    assert!(shared.app().shown().is_none(), "it goes with its handle");
    assert_eq!(written(&shared), "draf|t");
}

/// What a command shows while its page is up is over it, and the page is there after it.
#[tokio::test]
async fn what_comes_over_a_page_gives_it_back() {
    let shared = writing("draft");
    let first = shared.open_page(changeable()).await.expect("it opens");
    let second = shared.open_page(changeable()).await.expect("it opens");
    assert!(sees(&shared).contains("Rules › Rules › make"));
    let picked = answered(
        &shared,
        &[KeyCode::Enter],
        shared.pick("Which", vec![PickItem::new("one")]),
    );
    assert_eq!(picked.await, Ok(Some(0)));
    drop(first);
    assert!(sees(&shared).contains("Rules › Rules › make"));
    press(&shared, KeyCode::Esc);
    assert_eq!(second.next().await, None);
    assert!(shared.app().shown().is_none());

    let first = shared.open_page(changeable()).await.expect("it opens");
    let page = shared.page(Page::text("Over it", "words"));
    answered(&shared, &[KeyCode::Esc], page)
        .await
        .expect("shown");
    assert!(sees(&shared).contains("x Change"));
    let mut asks = Box::pin(first.ask(PageQuestion::new("Sure?")));
    assert!(asks.as_mut().now_or_never().is_none());
    assert!(sees(&shared).contains("Sure?"));
    drop(asks);
    assert!(!sees(&shared).contains("Sure?"));
    shared.app().hang_up();
    assert_eq!(first.next().await, None);
}

/// The code behind a page that stays up is the command's as well.
#[tokio::test]
async fn a_page_that_cannot_be_read_fails_the_command_that_goes_on() {
    struct Broken;
    impl BrowserSource for Broken {
        fn read(&self, _row: usize, _sheet: Sheet) -> Vec<PagePart> {
            panic!("no such rule")
        }
        fn find(&self, _text: &str) -> Vec<usize> {
            Vec::new()
        }
    }
    let shared = surface();
    let row = BrowserRow::new("make", BrowserCell::default(), vec![0]);
    let view = vec![BrowserView::new("All", Vec::new())];
    let rows = Page::browser("Rules", Browser::new(view, Vec::new(), vec![row]), Broken);
    let page = shared.open_page(rows).await.expect("it opens");
    let failed = std::panic::AssertUnwindSafe(page.next()).catch_unwind();
    let panic = failed.await.expect_err("the command does not go on");
    assert_eq!(panicked(&*panic), "no such rule");
}

/// Whoever only looked at a page that can be acted on has not had its work done, unless
/// the command says so.
#[tokio::test]
async fn a_page_with_actions_is_no_work_done() {
    let shared = writing("draft");
    let opens = |page: Page| async {
        let (opened, saw) = seen::watch(shared.open_page(page)).await;
        (opened.expect("it opens"), saw.did_its_work())
    };
    assert!(opens(Page::text("Words", "only")).await.1);
    let (page, done) = opens(changeable()).await;
    assert!(!done);
    press(&shared, KeyCode::Char('x'));
    page.next().await.expect("an act");
    let choices = vec![PageChoice::new("Keep")];
    let ((), saw) = seen::watch(async {
        let asks = page.ask(PageQuestion::new("Sure?").with_choices(choices));
        answered(&shared, &[KeyCode::Enter], asks).await;
        shared.print("Kept it");
    })
    .await;
    assert!(!saw.did_its_work());
}
