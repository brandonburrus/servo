use super::*;
use crate::app::NoteKind;
use crate::opening::tests::unsent;
use async_trait::async_trait;
use futures::future::BoxFuture;
use servo_agent_sdk::StoredSession;
use servo_agent_sdk::Warning;
use servo_agent_sdk::{CommittedPayload, SlashCommand};
use servo_agent_sdk::{NewSession, StartupAnswer, StartupStep, SwitchTo, WorktreeChoice};

fn note(text: &str) -> Warning {
    Warning::new(text, "check the mentioned path and retry the message")
}
use servo_agent_sdk::{SessionDriver, SessionOps, SessionRef, SessionSurfaces, Sessions};

/// The row and files of an inline-skill line, in order, with the files it named.
fn inline_rows(shared: &Shared, line: &str) -> Vec<Vec<String>> {
    shared
        .app()
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::User { text, files, .. } if text == line => Some(
                files
                    .iter()
                    .map(|file| format!("{}:{}", file.path, file.lines))
                    .collect(),
            ),
            _ => None,
        })
        .collect()
}

/// A move keeps the line an inline skill loaded from with its files and
/// mention notes on the replacement app, and sends the turn to the replacement.
#[tokio::test]
async fn an_inline_skill_turn_moved_to_a_new_session_keeps_its_row_files_and_notes() {
    let original = Taking::named("original");
    let replacement = Taking::named("replacement");
    let manager = Where::placing(vec![moved(
        Arc::clone(&replacement),
        "working in a new worktree",
        &[],
    )]);
    let shared = surface(&manager, None);
    let mut session: Arc<dyn SessionHandle> = original.clone();
    let line = "use /okf on @notes.txt";
    let files = vec![crate::mention::Mentioned {
        path: "notes.txt".to_owned(),
        lines: 3,
    }];
    shared.app().slashed_with(line, files.clone());
    shared
        .app()
        .restore_mention_notes(line, vec![note("read as text")]);
    let mut monitor = Monitor::default();

    let next = send_inline_skill_turn(
        &shared,
        &mut session,
        &caps(&manager),
        &mut monitor,
        InlineSkillTurn {
            turn: "<skill name=\"okf\">\nfollow the format\n</skill>".to_owned(),
            line,
            files,
            steer: false,
        },
    )
    .await
    .expect("the inline skill turn is sent");

    assert!(next.is_some(), "the replacement's stream is returned");
    assert_eq!(session.id(), replacement.id(), "the replacement is shown");
    assert_eq!(
        replacement.sent(),
        ["<skill name=\"okf\">\nfollow the format\n</skill>"]
    );
    assert!(original.sent().is_empty(), "the original was sent nothing");
    assert_eq!(
        inline_rows(&shared, line),
        [vec!["notes.txt:3".to_owned()]],
        "the line is shown once on the replacement with its file"
    );
    assert_eq!(
        shared.app().take_mention_notes(line),
        [note("read as text")],
        "what was said about the line's mentions follows it"
    );
}

/// A kept or already placed inline-skill turn sends and keeps its notes
/// without showing its row a second time.
#[tokio::test]
async fn a_kept_inline_skill_turn_keeps_its_row_once_and_its_notes() {
    for already_placed in [false, true] {
        let manager = Where::placing(vec![Ok(Placed::Kept { note: None })]);
        let shared = surface(&manager, None);
        shared.app().placed = already_placed;
        let original = Taking::named("original");
        let mut session: Arc<dyn SessionHandle> = original.clone();
        let line = "use /okf on @notes.txt";
        let files = vec![crate::mention::Mentioned {
            path: "notes.txt".to_owned(),
            lines: 3,
        }];
        shared.app().slashed_with(line, files.clone());
        shared
            .app()
            .restore_mention_notes(line, vec![note("read as text")]);
        let mut monitor = Monitor::default();

        send_inline_skill_turn(
            &shared,
            &mut session,
            &caps(&manager),
            &mut monitor,
            InlineSkillTurn {
                turn: "turn".to_owned(),
                line,
                files,
                steer: false,
            },
        )
        .await
        .expect("the inline skill turn is sent");

        assert_eq!(
            original.sent(),
            ["turn"],
            "already placed: {already_placed}"
        );
        assert_eq!(
            inline_rows(&shared, line),
            [vec!["notes.txt:3".to_owned()]],
            "already placed: {already_placed}"
        );
        assert_eq!(
            shared.app().take_mention_notes(line),
            [note("read as text")],
            "already placed: {already_placed}"
        );
    }
}

/// A placement that could not be settled discards the mention notes and
/// sends nothing.
#[tokio::test]
async fn a_held_inline_skill_turn_discards_its_notes_and_sends_nothing() {
    let manager = Where::placing(vec![Err(Error::Other("git failed".to_owned()))]);
    let shared = surface(&manager, None);
    let original = Taking::named("original");
    let mut session: Arc<dyn SessionHandle> = original.clone();
    let line = "use /okf on @notes.txt";
    shared.app().slashed_with(line, Vec::new());
    shared
        .app()
        .restore_mention_notes(line, vec![note("read as text")]);
    let mut monitor = Monitor::default();

    let next = send_inline_skill_turn(
        &shared,
        &mut session,
        &caps(&manager),
        &mut monitor,
        InlineSkillTurn {
            turn: "turn".to_owned(),
            line,
            files: Vec::new(),
            steer: false,
        },
    )
    .await
    .expect("a held placement is reported on the surface");

    assert!(next.is_none());
    assert!(original.sent().is_empty(), "nothing was sent");
    assert!(
        shared.app().take_mention_notes(line).is_empty(),
        "what was said about a line that never became a turn is dropped"
    );
    assert!(
        shared.app().blocks.iter().any(|block| matches!(
            block,
            Block::Failure { problem, .. } if problem == "git failed"
        )),
        "the placement failure is shown"
    );
}

/// A steered inline-skill turn goes through steer, and a session that queues
/// it as a turn of its own puts the line in the queue.
#[tokio::test]
async fn a_steered_inline_skill_turn_uses_steer_and_shows_where_it_was_delivered() {
    let turn = TurnId::new("t1");
    let session = Taking::delivering("original", Delivery::Steered(turn.clone()));
    let manager = Where::placing(vec![Ok(Placed::Kept { note: None })]);
    let shared = surface(&manager, None);
    let mut handle: Arc<dyn SessionHandle> = session.clone();
    let line = "use /okf on @notes.txt";
    shared.app().slashed_with(line, Vec::new());
    shared
        .app()
        .restore_mention_notes(line, vec![note("read as text")]);
    let mut monitor = Monitor::default();

    send_inline_skill_turn(
        &shared,
        &mut handle,
        &caps(&manager),
        &mut monitor,
        InlineSkillTurn {
            turn: "turn".to_owned(),
            line,
            files: Vec::new(),
            steer: true,
        },
    )
    .await
    .expect("the inline skill turn is steered");

    assert_eq!(session.steered(), ["turn"]);
    assert!(session.sent().is_empty(), "steer does not send a turn");
    assert_eq!(shared.app().steering.len(), 1);
    assert_eq!(shared.app().steering[0].text, line);
    assert_eq!(shared.app().steering[0].turn, turn);
    assert_eq!(
        shared.app().take_mention_notes(line),
        [note("read as text")]
    );

    let queued = Taking::delivering("queued", Delivery::Queued(TurnId::new("t2")));
    let manager = Where::placing(vec![Ok(Placed::Kept { note: None })]);
    let shared = surface(&manager, None);
    let mut handle: Arc<dyn SessionHandle> = queued.clone();
    shared.app().slashed_with(line, Vec::new());
    shared
        .app()
        .restore_mention_notes(line, vec![note("read as text")]);

    send_inline_skill_turn(
        &shared,
        &mut handle,
        &caps(&manager),
        &mut monitor,
        InlineSkillTurn {
            turn: "turn".to_owned(),
            line,
            files: Vec::new(),
            steer: true,
        },
    )
    .await
    .expect("a queued inline skill turn is accepted");

    assert_eq!(queued.steered(), ["turn"]);
    assert!(
        queued.sent().is_empty(),
        "the queued turn is shown, not sent"
    );
    assert_eq!(shared.app().queued, [line], "the line waits in the dock");
    assert!(shared.app().steering.is_empty());
    assert_eq!(
        shared.app().take_mention_notes(line),
        [note("read as text")]
    );
}

/// A line that names a skill comes back as any other steer does when it is refused: what
/// was typed, not what was loaded for it.
#[tokio::test]
async fn an_inline_skill_turn_the_session_will_not_be_steered_by_comes_back() {
    let session = Taking::named("original");
    *session.refuses.lock().expect("the record is not poisoned") =
        Some(Error::Other("no more room".to_owned()));
    let manager = Where::placing(vec![Ok(Placed::Kept { note: None })]);
    let shared = surface(&manager, None);
    let mut handle: Arc<dyn SessionHandle> = session;
    let line = "use /okf on @notes.txt";
    shared.app().slashed_with(line, Vec::new());
    shared
        .app()
        .restore_mention_notes(line, vec![note("read as text")]);

    send_inline_skill_turn(
        &shared,
        &mut handle,
        &caps(&manager),
        &mut Monitor::default(),
        InlineSkillTurn {
            turn: "turn".to_owned(),
            line,
            files: Vec::new(),
            steer: true,
        },
    )
    .await
    .expect("reported on the surface");

    assert_eq!(given_back(&shared).0, line);
    let said = match shared.app().blocks.last() {
        Some(Block::Note { text, .. }) => text.clone(),
        _ => String::new(),
    };
    assert_eq!(said, unsent("of the error above"));
    assert!(shared.app().take_mention_notes(line).is_empty());
}

/// A command that panics is a line in the transcript, not an unwind through
/// the loop that closes the session: the surface is still there to say so.
#[tokio::test]
async fn a_command_that_panics_is_said_rather_than_unwound() {
    let said = caught("boom", async { panic!("it fell over") }).await;
    let said = said.expect("the panic is reported");
    assert_eq!(
        said.problem, "/boom panicked: it fell over",
        "the surface says what the command did"
    );
    assert!(
        said.hint.contains("disable or update the boom plugin"),
        "the refusal says how to resolve the panic: {}",
        said.hint
    );
    let said = caught("quiet", async { Ok(()) }).await;
    assert!(
        said.is_none(),
        "a command that worked says nothing of its own"
    );
}

fn key(code: KeyCode, modifiers: KeyModifiers) -> Input {
    Input::Key(KeyEvent::new(code, modifiers))
}

/// Esc and Ctrl-C end the wait for a cancellable command, and nothing else does:
/// not another key, not Ctrl-C's neighbours, not a key going back up.
#[test]
fn only_escape_and_ctrl_c_cancel_a_command() {
    assert!(cancels(&key(KeyCode::Esc, KeyModifiers::NONE)));
    assert!(cancels(&key(KeyCode::Char('c'), KeyModifiers::CONTROL)));

    for other in [
        key(KeyCode::Char('c'), KeyModifiers::NONE),
        key(KeyCode::Char('d'), KeyModifiers::CONTROL),
        key(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        ),
        key(KeyCode::Enter, KeyModifiers::NONE),
        key(KeyCode::Esc, KeyModifiers::SHIFT),
        Input::Resize(80, 24),
        Input::Paste("c".to_owned()),
    ] {
        assert!(!cancels(&other), "{other:?}");
    }
    let mut released = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    released.kind = KeyEventKind::Release;
    assert!(
        !cancels(&Input::Key(released)),
        "a key going up is not a press"
    );
}

pub(crate) fn entry<T: SlashCommand + 'static>(command: T) -> Arc<SlashCommandEntry> {
    Arc::new(SlashCommandEntry::ordinary(Arc::new(command)))
}

struct Dropped(Arc<std::sync::atomic::AtomicBool>);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// A cancel drops the command where it waits: nothing after its `await` runs, and
/// whatever it held is released, which is how the summarizer behind it is stopped.
#[tokio::test]
async fn a_cancel_drops_the_command_mid_wait() {
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (held, ran) = (Dropped(Arc::clone(&dropped)), Arc::clone(&finished));
    let command = async move {
        let _held = held;
        std::future::pending::<()>().await;
        ran.store(true, std::sync::atomic::Ordering::SeqCst);
    };

    let outcome = race(command, async {}).await;

    assert!(outcome.is_none(), "a cancel gives no outcome");
    assert!(dropped.load(std::sync::atomic::Ordering::SeqCst));
    assert!(!finished.load(std::sync::atomic::Ordering::SeqCst));
}

/// A command that finishes first returns what it returned, and the cancel that
/// was never heard is simply dropped.
#[tokio::test]
async fn a_command_that_finishes_first_returns_its_outcome() {
    let outcome = race(async { 7 }, std::future::pending::<()>()).await;
    assert_eq!(outcome, Some(7));
}

use servo_agent_sdk::{
    ChildSpec, Delivery, FrontendServices, ListFilter, Listing, ModelInfo, Placed, ResumeTarget,
    Spawned,
};
use servo_agent_sdk::{
    SessionId, SessionInfo, SessionSnapshot, Sha256Hex, TurnId, TurnReason, TurnRecord,
};

/// The name is matched without the case it was typed in, so `/Help` finds
/// `/help`, and the rest of the line arrives as an argument with its own
/// whitespace already trimmed.
#[test]
fn a_line_splits_into_a_name_and_its_arguments() {
    assert_eq!(route("/help"), ("help".to_owned(), ""));
    assert_eq!(route("  /Help  "), ("help".to_owned(), ""));
    assert_eq!(route("/model gpt-5"), ("model".to_owned(), "gpt-5"));
    assert_eq!(route("/resume   abc  "), ("resume".to_owned(), "abc"));
    assert_eq!(route("/"), ("".to_owned(), ""));
}

/// Leaving mid-turn is leaving, not waiting: the turn is abandoned, and the
/// session is closed as interrupted rather than as completed.
#[test]
fn a_quit_mid_turn_is_an_interrupted_turn() {
    assert_eq!(
        last_turn(true, true, None),
        TurnReason::Interrupted,
        "the turn was abandoned"
    );
    assert_eq!(
        last_turn(true, false, None),
        TurnReason::Completed,
        "an idle session has no turn to abandon"
    );
    assert_eq!(
        last_turn(false, true, Some(TurnReason::Stopped)),
        TurnReason::Stopped,
        "a turn that ended says how"
    );
    assert_eq!(
        last_turn(true, true, Some(TurnReason::Completed)),
        TurnReason::Interrupted,
        "a second turn left running is not the first turn's success"
    );
    assert_eq!(
        last_turn(false, true, Some(TurnReason::Error)),
        TurnReason::Error
    );
}

/// A turn that ended is closed on the outcome the session reports, not on the
/// log: a finish that never reached the log leaves the folded log behind, and
/// a session switched away from after that is not a success. A session that
/// has ended no turn here answers with nothing to close on, so the log it was
/// resumed from answers instead.
#[tokio::test]
async fn a_switch_closes_on_the_turn_that_ended_not_the_log() {
    let ended =
        |outcome: Option<TurnReason>, logged: Option<TurnReason>| Finished::ended(outcome, logged);
    let completed = Some(TurnReason::Completed);
    assert_eq!(
        ended_as(&ended(Some(TurnReason::Error), completed), completed).await,
        EndReason::Error,
        "the log did not get the finish, and the turn still failed"
    );
    let stopped = Some(TurnReason::Stopped);
    assert_eq!(
        ended_as(&ended(None, stopped), stopped).await,
        EndReason::Completed,
        "a resume that ran no turn closes on the last one it had"
    );
    assert_eq!(
        ended_as(&ended(None, None), None).await,
        EndReason::Completed,
        "a session with no turn at all has nothing to call a failure"
    );
}

/// The row that shows the model reads the session's own answer, which exists
/// before any turn is committed: a session that has sent none has no
/// `session.created` in its log, and the model it would use is still a fact.
/// A handle that cannot answer falls back to the one the command line named.
#[test]
fn the_model_a_session_would_ask_outlives_its_empty_log() {
    let fresh = Finished::ended_with(None, None, "anthropic/claude-sonnet-5");
    assert_eq!(
        asked(&fresh, Some("gpt-5")),
        "anthropic/claude-sonnet-5",
        "the session's own answer beats the command line's"
    );
    let muted = Finished::ended(None, None);
    assert_eq!(asked(&muted, Some("gpt-5")), "gpt-5");
    assert_eq!(asked(&muted, None), "", "nothing is named by either");
}

/// A session that answers about the last turn it ran and the last turn its log
/// records, which a real session keeps in step until a write fails.
struct Finished {
    outcome: Option<TurnReason>,
    logged: Option<TurnReason>,
    /// The model it would ask, which no committed turn has named yet.
    model: &'static str,
    /// What the log says the session itself is, when it says anything.
    info: Option<SessionInfo>,
    /// How long after being asked the session counts itself idle.
    settles_after: Duration,
}

impl Finished {
    /// A session whose log records the last turn it ran and the one it ended,
    /// and whose own answer about its model is `model`.
    fn ended_with(
        outcome: Option<TurnReason>,
        logged: Option<TurnReason>,
        model: &'static str,
    ) -> Self {
        Self {
            outcome,
            logged,
            model,
            info: None,
            settles_after: Duration::ZERO,
        }
    }

    /// A session that has said its turn completed and is still `after` from
    /// counting itself idle.
    fn settling(after: Duration) -> Self {
        Self {
            settles_after: after,
            ..Self::ended(Some(TurnReason::Completed), None)
        }
    }

    /// A session whose log records the last turn it ran and the one it ended.
    fn ended(outcome: Option<TurnReason>, logged: Option<TurnReason>) -> Self {
        Self::ended_with(outcome, logged, "")
    }

    /// A session whose log says what it is on and where it runs.
    fn on(model: &str) -> Self {
        Self {
            info: Some(SessionInfo::new(
                SessionId::new("finished"),
                "/work".to_owned(),
                model.to_owned(),
                "a".to_owned(),
                "chat".to_owned(),
                "local".to_owned(),
                "0.0.0".to_owned(),
                Sha256Hex::new("0".repeat(64)),
                None,
            )),
            ..Self::ended(None, None)
        }
    }

    /// A session whose log says nothing about itself.
    fn quiet() -> Self {
        Self::ended(None, None)
    }
}

#[async_trait]
impl SessionRef for Finished {
    fn id(&self) -> SessionId {
        SessionId::new("finished")
    }

    fn depth(&self) -> u8 {
        0
    }

    fn model(&self) -> String {
        self.model.to_owned()
    }
}

#[async_trait]
impl SessionOps for Finished {
    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(Error::Other("this session starts no children".into()))
    }
}

#[async_trait]
impl SessionDriver for Finished {
    async fn ask(&self, _task: &str) -> Result<String> {
        Err(Error::Other("this session takes no tasks".into()))
    }

    async fn send(&self, _input: servo_agent_sdk::Input) -> Result<TurnId> {
        Err(Error::Other("this session takes no input".into()))
    }

    async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
        Err(Error::Other("this session streams nothing".into()))
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        Ok(SessionSnapshot::new(
            self.info.clone(),
            SessionSnapshot::default().messages,
            SessionSnapshot::default().ids,
            self.logged
                .map(|reason| TurnRecord::new(TurnId::new("turn"), Some(reason)))
                .into_iter()
                .collect(),
            SessionSnapshot::default().last_message_id,
            SessionSnapshot::default().warnings,
            SessionSnapshot::default().model_errors,
            SessionSnapshot::default().retries,
            SessionSnapshot::default().reaped,
            SessionSnapshot::default().edits,
            SessionSnapshot::default().approvals,
            SessionSnapshot::default().questions,
        ))
    }

    async fn interrupt(&self) -> Result<()> {
        Ok(())
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        // Guarded: even a zero sleep is not ready on its first poll.
        if !self.settles_after.is_zero() {
            tokio::time::sleep(self.settles_after).await;
        }
        self.outcome.map_or_else(
            || Err(Error::Invalid("no turn has ended here".into())),
            |reason| Ok(TurnOutcome::new(TurnId::new("turn"), reason, "")),
        )
    }

    async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
        Err(Error::Other("this session stays on its model".into()))
    }
}

/// The surface exits with what `servo run` exits with for the same turn, so a
/// script that checks the code does not have to know which surface ran.
#[test]
fn a_finished_turn_is_a_successful_exit() {
    assert_eq!(exit_code(TurnReason::Completed), 0);
    assert_eq!(exit_code(TurnReason::Stopped), 0);
    assert_eq!(exit_code(TurnReason::Interrupted), 3);
    assert_eq!(exit_code(TurnReason::Error), 1);
}

/// The finish of a turn is on the stream before the session is idle, so a quit
/// right behind it must not read as leaving a turn that was still running.
#[tokio::test(start_paused = true)]
async fn leaving_an_idle_screen_waits_for_the_session_to_agree() {
    let session = Finished::settling(Duration::from_millis(10));
    let outcome = outcome_on_leaving(&session, false).await;
    assert_eq!(
        outcome.and_then(Result::ok).map(|outcome| outcome.reason),
        Some(TurnReason::Completed)
    );
}

/// A person leaving mid-turn is not held for the reply to finish.
#[tokio::test(start_paused = true)]
async fn leaving_mid_turn_asks_the_session_once() {
    let session = Finished::settling(Duration::from_millis(10));
    let began = tokio::time::Instant::now();
    assert!(outcome_on_leaving(&session, true).await.is_none());
    assert_eq!(began.elapsed(), Duration::ZERO);
}

/// What follows a turn can run for as long as a hook likes, and the screen is
/// not held for it: that turn is left unfinished.
#[tokio::test(start_paused = true)]
async fn leaving_gives_a_session_that_stays_busy_a_bounded_wait() {
    let session = Finished::settling(SETTLE);
    let began = tokio::time::Instant::now();
    assert!(outcome_on_leaving(&session, false).await.is_none());
    assert_eq!(began.elapsed(), QUIET);
}

/// A stream answers that nothing is ready between its own events, so a drain
/// that reads once, or stops at the first read that had to wait, leaves the
/// rest of the turn behind — and the outcome settles what those events said.
#[tokio::test]
async fn a_turn_is_drained_past_the_reads_that_had_to_wait() {
    let items = vec![closing("t1"), closing("t2")];
    let mut stream: EventStream = Box::pin(futures::stream::iter(items).then(|item| async move {
        tokio::task::yield_now().await;
        item
    }));
    let deadline = tokio::time::Instant::now() + SETTLE;
    let mut read = 0;
    while next_before(&mut stream, deadline).await.is_some() {
        read += 1;
    }
    assert_eq!(read, 2, "both events were read, each one a wait later");
}

/// The drain ends at the event that closes the turn being settled: another
/// turn's end, and anything else, is not the boundary.
#[test]
fn only_the_turn_that_ended_closes_the_drain() {
    assert!(closes_turn(&closing("t1"), Some(&turn("t1"))));
    assert!(!closes_turn(&closing("t2"), Some(&turn("t1"))));
    assert!(!closes_turn(&closing("t1"), None), "no turn to stop at");
}

/// A turn whose last events never arrive is given up on, so the surface
/// leaves instead of waiting on a writer that cannot finish the turn.
#[tokio::test]
async fn a_turn_with_no_events_left_stops_the_drain() {
    let mut stream: EventStream = Box::pin(futures::stream::pending());
    let deadline = tokio::time::Instant::now() + SETTLE;
    assert!(next_before(&mut stream, deadline).await.is_none());
}

/// The events that can change the effective effort are the ones the loop
/// refreshes from the session after folding; a delta or a tool finish is not
/// one, and no refresh is spent on it.
#[test]
fn only_events_that_can_change_the_effort_ask_for_a_refresh() {
    let event = |payload| StreamItem::Event {
        event: Box::new(servo_agent_sdk::Event::committed(
            1,
            "1970-01-01T00:00:00.000Z",
            payload,
        )),
        queued_at_unix_us: None,
    };
    assert!(touches_reasoning(&event(
        CommittedPayload::ReasoningChanged {
            reasoning_effort: None,
        }
    )));
    assert!(touches_reasoning(&event(CommittedPayload::ModelChanged {
        provider: "a".to_owned(),
        model: "b".to_owned(),
        api: "chat".to_owned(),
    })));
    // A reload can move the model's default level without any override.
    assert!(touches_reasoning(&event(
        CommittedPayload::SessionReloaded {
            system_prompt_sha256: servo_agent_sdk::Sha256Hex::new("abc"),
            system_prompt_blob: servo_agent_sdk::BlobRef::new("sha256:abc"),
            plugins: Vec::new(),
            api: None,
            executor: None,
            reasoning_effort_cleared: false,
        }
    )));
    assert!(!touches_reasoning(&closing("t1")));
}

/// The end of a turn, as the stream writes it.
fn closing(id: &str) -> StreamItem {
    StreamItem::Event {
        event: Box::new(servo_agent_sdk::Event::committed(
            1,
            "1970-01-01T00:00:00.000Z",
            CommittedPayload::TurnFinished {
                turn_id: turn(id),
                reason: TurnReason::Completed,
                stopped_by: None,
            },
        )),
        queued_at_unix_us: None,
    }
}

/// A turn, named the way the events name it.
fn turn(id: &str) -> TurnId {
    TurnId::from(id.to_owned())
}

/// A close that failed is this run's failure, not the process's: the surface
/// did appear, it ran, and the resume line it prints is the only pointer to
/// what the log kept. A run that exits clean is reported as clean.
#[test]
fn a_close_that_failed_fails_the_run_rather_than_the_start() {
    let id = SessionId::from("s1".to_owned());
    let failed = servo_agent_sdk::Error::Other("the log is not writable".to_owned());
    let palette = servo_agent_sdk::palette::Palette::none();
    assert_eq!(
        finish(&id, true, TurnReason::Completed, Some(&failed), &palette),
        1
    );
    assert_eq!(
        finish(&id, true, TurnReason::Completed, None, &palette),
        0,
        "a session that closed cleanly exits clean"
    );
    assert_eq!(
        finish(&id, true, TurnReason::Interrupted, Some(&failed), &palette),
        3,
        "the turn's own reason still decides the code when it says more"
    );
}

/// A turn is closed as the reason it ended with, and a stopped turn is a turn
/// that ran to a stop rather than a failure: what the session's end hooks are
/// told is the difference between a `/stop` and a crash.
#[test]
fn a_turn_is_closed_as_the_reason_it_ended_with() {
    assert_eq!(end_reason(TurnReason::Completed), EndReason::Completed);
    assert_eq!(
        end_reason(TurnReason::Stopped),
        EndReason::Completed,
        "stopping a turn is not failing it"
    );
    assert_eq!(
        end_reason(TurnReason::Interrupted),
        EndReason::Interrupted,
        "a turn cut short is not one that finished"
    );
    assert_eq!(end_reason(TurnReason::Error), EndReason::Error);
}

/// A command that fails is a line in the transcript in its own words, so a
/// `/model` that could not be taken says why rather than being swallowed.
#[tokio::test]
async fn a_command_that_fails_says_what_it_failed_with() {
    let said = caught("model", async {
        Err(Error::Other("no model is named `x/y`".to_owned()))
    })
    .await;
    let said = said.expect("the command failure is reported");
    assert_eq!(
        said.problem, "no model is named `x/y`",
        "the command's own words reach the transcript"
    );
    assert_eq!(
        said.hint, "reload the plugin or try the command again",
        "the refusal says how to resolve the failure"
    );
    let said = caught("model", async {
        Err(Error::Invalid("the name is empty".to_owned()))
    })
    .await
    .expect("the invalid argument is reported");
    assert_eq!(
        said.problem, "Invalid: the name is empty",
        "the kind of failure is part of what it says"
    );
    assert_eq!(
        said.hint, "reload the plugin or try the command again",
        "the refusal names the next step"
    );
}

/// A panic carries whatever it was given, and one that carried nothing says so
/// rather than reporting an empty reason: a line that reads `panicked:` with
/// nothing after it tells a reader nothing.
#[test]
fn a_panic_with_no_message_still_says_something() {
    assert_eq!(
        panicked(&42_u8),
        "it gave no reason",
        "a panic that carried no message is said to have carried none"
    );
    assert_eq!(panicked(&"a borrowed reason"), "a borrowed reason");
    assert_eq!(
        panicked(&String::from("an owned reason")),
        "an owned reason",
        "a formatted panic is read out of the string it carried"
    );
}

/// A lag notice and an event that is not the turn's end leave the drain
/// running: a reader that fell behind is not a turn that finished, and only the
/// event written last closes it.
#[test]
fn a_lag_notice_does_not_close_the_drain() {
    assert!(
        !closes_turn(&StreamItem::Lagged { dropped: 3 }, Some(&turn("t1"))),
        "dropped events are not a turn ending"
    );
    assert!(
        !closes_turn(&started("t1"), Some(&turn("t1"))),
        "a turn starting is not the same turn finishing"
    );
    assert!(
        !closes_turn(&started("t2"), Some(&turn("t1"))),
        "another turn starting is no boundary either"
    );
}

/// The start of a turn, as the stream writes it.
fn started(id: &str) -> StreamItem {
    StreamItem::Event {
        event: Box::new(servo_agent_sdk::Event::committed(
            1,
            "1970-01-01T00:00:00.000Z",
            CommittedPayload::TurnStarted { turn_id: turn(id) },
        )),
        queued_at_unix_us: None,
    }
}

/// A fresh subscription answers with what the log already had before the first
/// frame is drawn, and it is read out rather than waited on: a surface that
/// awaited its own replay would open on an empty transcript.
#[tokio::test]
async fn a_subscription_is_drained_of_what_it_already_has() {
    let mut ready: EventStream =
        Box::pin(futures::stream::iter(vec![closing("t1"), closing("t2")]));
    assert_eq!(
        drain(&mut ready).len(),
        2,
        "everything the log had is taken before the first frame"
    );
    assert!(
        drain(&mut ready).is_empty(),
        "a drained stream has nothing left to give"
    );
    let mut quiet: EventStream = Box::pin(futures::stream::pending());
    assert!(
        drain(&mut quiet).is_empty(),
        "an empty replay is read as empty rather than waited on"
    );
}

/// Switching sessions adopts the destination workspace's presentation settings
/// instead of keeping the settings of the session being replaced.
#[test]
fn a_switch_adopts_the_destination_workspaces_presentation() {
    let manager = Where::default();
    *manager
        .presentation
        .lock()
        .expect("the record is not poisoned") = Some(
        servo_agent_sdk::Presentation::default()
            .with_commands(servo_agent_sdk::CommandLevel::Output)
            .with_transcript(servo_agent_sdk::TranscriptVerbosity::Full)
            .with_submit_while_running(servo_agent_sdk::SubmitWhileRunning::Queue),
    );
    let info = Finished::on("a/model").info.expect("the session has info");
    let mut app = App::new(String::new(), History::at(None));
    app.commands = servo_agent_sdk::CommandLevel::Description;
    app.transcript = servo_agent_sdk::TranscriptVerbosity::Condensed;
    apply_presentation(&mut app, Some(&manager), Some(&info.cwd));
    assert_eq!(app.commands, servo_agent_sdk::CommandLevel::Output);
    assert_eq!(app.transcript, servo_agent_sdk::TranscriptVerbosity::Full);
    assert_eq!(
        app.submit_while_running,
        servo_agent_sdk::SubmitWhileRunning::Queue,
        "what Enter does is the destination workspace's too"
    );
}

/// A manager that only writes down what it was asked to open, so the request a
/// surface makes can be read back without a store behind it.
#[derive(Default)]
struct Where {
    /// Held by a create until the test lets it go, when there is one.
    gate: Option<Arc<tokio::sync::Notify>>,
    created: std::sync::Mutex<Vec<CreateOpts>>,
    resumed: std::sync::Mutex<Vec<ResumeOpts>>,
    presentation: std::sync::Mutex<Option<servo_agent_sdk::Presentation>>,
    /// What being asked where a session belongs answers, oldest first. Asked
    /// past the end, it keeps the session where it is.
    placements: std::sync::Mutex<std::collections::VecDeque<Result<Placed>>>,
    /// How many times it was asked where a session belongs.
    asked: std::sync::Mutex<usize>,
    closed: std::sync::Mutex<Vec<SessionId>>,
    /// The prompt adornments the destination session reports, if any.
    adornments: std::sync::Mutex<Option<Vec<Arc<dyn PromptAdornment>>>>,
    /// The slash commands the opened session reports, if any.
    commands: std::sync::Mutex<Option<Vec<Arc<SlashCommandEntry>>>>,
    /// The live statuses the opened session reports, if any.
    statuses: std::sync::Mutex<Option<Vec<Arc<dyn StatusContribution>>>>,
    /// What settling the project comes to; there is nothing to settle without one.
    startup: std::sync::Mutex<Option<Result<StartupStep>>>,
}

impl Where {
    /// A manager whose project settles as `step`.
    fn starting(step: Result<StartupStep>) -> Arc<Self> {
        Arc::new(Self {
            startup: std::sync::Mutex::new(Some(step)),
            ..Self::default()
        })
    }

    /// A manager whose answers to where a session belongs are `answers`.
    fn placing(answers: Vec<Result<Placed>>) -> Arc<Self> {
        let manager = Self::default();
        *manager
            .placements
            .lock()
            .expect("the record is not poisoned") = answers.into();
        Arc::new(manager)
    }

    fn asked(&self) -> usize {
        *self.asked.lock().expect("the record is not poisoned")
    }

    fn closed(&self) -> Vec<SessionId> {
        self.closed
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    fn created(&self) -> Vec<CreateOpts> {
        self.created
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    fn resumed(&self) -> Vec<ResumeOpts> {
        self.resumed
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }
}

#[async_trait]
impl Sessions for Where {
    async fn create(&self, opts: CreateOpts) -> Result<Opened> {
        self.created
            .lock()
            .expect("the record is not poisoned")
            .push(opts);
        if let Some(gate) = &self.gate {
            gate.notified().await;
        }
        Ok(Opened::new(Arc::new(Finished::quiet())))
    }

    async fn resume(&self, opts: ResumeOpts) -> Result<Opened> {
        self.resumed
            .lock()
            .expect("the record is not poisoned")
            .push(opts);
        Ok(
            Opened::new(Arc::new(Finished::quiet())).with_warnings(vec![Warning::new(
                "the session was started by a newer build",
                "restart Servo with the newer build before resuming it",
            )]),
        )
    }

    async fn list(&self, _filter: ListFilter) -> Result<Listing> {
        Ok(Listing::default())
    }

    fn models(&self) -> Vec<String> {
        Vec::new()
    }

    async fn close(&self, session: Arc<dyn SessionHandle>, _reason: EndReason) -> Result<()> {
        self.closed
            .lock()
            .expect("the record is not poisoned")
            .push(session.id());
        Ok(())
    }

    async fn fork(&self, _opts: servo_agent_sdk::ForkOpts) -> Result<servo_agent_sdk::Forked> {
        Err(Error::Invalid("this manager cannot fork".to_owned()))
    }
}

#[async_trait]
impl servo_agent_sdk::SessionControl for Where {
    async fn startup(&self) -> Result<StartupStep> {
        self.startup
            .lock()
            .expect("the record is not poisoned")
            .take()
            .unwrap_or_else(|| Ok(StartupStep::Ready(StartupAnswer::proceed())))
    }

    async fn before_first_send(&self, _session: &Arc<dyn SessionHandle>) -> Result<Placed> {
        *self.asked.lock().expect("the record is not poisoned") += 1;
        self.placements
            .lock()
            .expect("the record is not poisoned")
            .pop_front()
            .unwrap_or(Ok(Placed::Kept { note: None }))
    }
}

impl SessionSurfaces for Where {
    fn presentation(&self, _cwd: &Path) -> servo_agent_sdk::Presentation {
        self.presentation
            .lock()
            .expect("the record is not poisoned")
            .unwrap_or_default()
    }

    fn prompt_adornments(
        &self,
        _session: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<dyn PromptAdornment>>> {
        self.adornments
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    fn slash_commands(
        &self,
        _session: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<SlashCommandEntry>>> {
        self.commands
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    fn statuses(
        &self,
        _session: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<dyn StatusContribution>>> {
        self.statuses
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }
}

/// The capabilities of a host whose one manager provides all of them.
fn caps(manager: &Arc<Where>) -> Capabilities {
    Capabilities {
        sessions: Arc::clone(manager) as Arc<dyn Sessions>,
        control: Some(Arc::clone(manager) as Arc<dyn servo_agent_sdk::SessionControl>),
        surfaces: Some(Arc::clone(manager) as Arc<dyn SessionSurfaces>),
    }
}

/// A status with a fixed label, so a test can tell whose status won.
pub(crate) struct Fixed(pub(crate) &'static str);

impl StatusContribution for Fixed {
    fn id(&self) -> &'static str {
        self.0
    }

    fn status(&self) -> Option<String> {
        Some(self.0.to_owned())
    }
}

/// The manager's answer that the session was rebuilt as `session`, in a new
/// worktree, with `note` to show and `warnings` to say.
fn moved(session: Arc<Taking>, note: &str, warnings: &[&str]) -> Result<Placed> {
    Ok(Placed::Moved {
        opened: Opened::new(session).with_warnings(
            warnings
                .iter()
                .map(|said| Warning::new(*said, "resolve the reported condition and reopen"))
                .collect(),
        ),
        note: note.to_owned(),
    })
}

/// The first prompt of a session the manager moved goes to the replacement,
/// and the session it was typed into is never sent it.
#[tokio::test]
async fn a_first_prompt_goes_to_the_session_the_manager_moved_it_to() {
    let replacement = Taking::named("replacement");
    let manager = Where::placing(vec![moved(
        Arc::clone(&replacement),
        "working in a new worktree",
        &[],
    )]);
    let shared = surface(&manager, None);
    let original = Taking::named("original");
    let mut session: Arc<dyn SessionHandle> = original.clone();

    deliver(
        &shared,
        &mut session,
        &caps(&manager),
        &mut Monitor::default(),
        "fix it".to_owned(),
    )
    .await
    .expect("the prompt is delivered");

    assert_eq!(replacement.sent(), ["fix it"]);
    assert!(original.sent().is_empty(), "the original was sent nothing");
    assert_eq!(session.id(), replacement.id(), "the replacement is shown");
}

/// The session a first prompt was moved away from committed nothing and is
/// closed, so nothing it opened outlives the move.
#[tokio::test]
async fn the_session_a_first_prompt_moved_away_from_is_closed() {
    let replacement = Taking::named("replacement");
    let manager = Where::placing(vec![moved(replacement, "working in a new worktree", &[])]);
    let shared = surface(&manager, None);
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");

    let mut monitor = Monitor::default();
    deliver(
        &shared,
        &mut session,
        &caps(&manager),
        &mut monitor,
        "fix it".to_owned(),
    )
    .await
    .expect("the prompt is delivered");

    within(monitor.calls.next()).await.expect("it is closed");
    assert_eq!(manager.closed(), [SessionId::new("original")]);
}

/// A turn a command submits before any prompt has been typed (a skill
/// loaded as the very first thing, say) must settle placement the same
/// way a typed first prompt does: skipping it would leave the session
/// unplaced for the next typed prompt to ask the manager again, and
/// possibly move the session out from under the turn this one just sent.
#[tokio::test]
async fn settling_placement_for_a_submitted_turn_moves_the_session_like_a_typed_prompt_does() {
    let replacement = Taking::named("replacement");
    let manager = Where::placing(vec![moved(
        Arc::clone(&replacement),
        "working in a new worktree",
        &[],
    )]);
    let shared = surface(&manager, None);
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");

    let settled = settle_placement(
        &shared,
        &mut session,
        &caps(&manager),
        &mut Monitor::default(),
    )
    .await
    .expect("placement settles");
    assert!(matches!(settled, Settled::Moved(_)), "a move is reported");
    assert_eq!(session.id(), replacement.id(), "the replacement is shown");
    assert!(shared.app().placed, "placed is set either way");

    // Settled once, a second call (as a second submitted turn would make)
    // does nothing further.
    let again = settle_placement(
        &shared,
        &mut session,
        &caps(&manager),
        &mut Monitor::default(),
    )
    .await
    .expect("still settled");
    assert!(matches!(again, Settled::AlreadyPlaced));
}

/// The session a line sent early is moved to is the one the person first sees, so what the
/// start had to say is said there, once, until they send a line of their own.
#[tokio::test]
async fn a_move_for_a_line_sent_early_keeps_the_startup_warnings() {
    let warning = |said: &str| Warning::new(said, "resolve the reported condition");
    let replacement = Taking::named("replacement");
    let manager = Where::placing(vec![moved(
        Arc::clone(&replacement),
        "working in a new worktree",
        &["said by both"],
    )]);
    let shared = surface(&manager, None);
    shared
        .app()
        .replay([], &[warning("said at the start"), warning("said by both")]);
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");
    let warnings = |shared: &Shared| -> Vec<String> {
        let app = shared.app();
        let said = app.blocks.iter().filter_map(|block| match block {
            Block::Warning { message, .. } => Some(message.clone()),
            _ => None,
        });
        said.collect()
    };

    deliver(
        &shared,
        &mut session,
        &caps(&manager),
        &mut Monitor::default(),
        "sent early".to_owned(),
    )
    .await
    .expect("the prompt is delivered");
    assert_eq!(replacement.sent(), ["sent early"]);
    assert_eq!(warnings(&shared), ["said by both", "said at the start"]);

    shared.app().input.insert("theirs");
    let action = shared.app().key(KeyEvent::from(KeyCode::Enter));
    let line = match action {
        Action::Send(line) | Action::Steer(line) => line,
        _ => panic!("it is sent"),
    };
    deliver(
        &shared,
        &mut session,
        &caps(&manager),
        &mut Monitor::default(),
        line,
    )
    .await
    .expect("the prompt is delivered");
    assert_eq!(warnings(&shared), ["said by both"], "the move's own stays");
}

/// The manager's word on where the replacement works is in the transcript
/// the replacement is shown with, not the one the move put away.
#[tokio::test]
async fn the_note_of_a_move_is_in_the_replacements_transcript() {
    let replacement = Taking::named("replacement");
    let manager = Where::placing(vec![moved(
        replacement,
        "working in worktree `fix` on branch `servo/fix`",
        &[],
    )]);
    let shared = surface(&manager, None);
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");

    deliver(
        &shared,
        &mut session,
        &caps(&manager),
        &mut Monitor::default(),
        "fix it".to_owned(),
    )
    .await
    .expect("the prompt is delivered");

    assert!(
        shared.app().blocks.iter().any(|block| matches!(
            block,
            Block::Note { kind: NoteKind::Feedback, text } if text == "working in worktree `fix` on branch `servo/fix`"
        )),
        "the note is shown"
    );
}

/// A session the manager keeps in place, for a reason worth saying, says it
/// where a command's printing goes, and the prompt goes to that same session.
#[tokio::test]
async fn a_kept_session_shows_why_and_takes_the_prompt_itself() {
    let manager = Where::placing(vec![Ok(Placed::Kept {
        note: Some("not a git checkout; working in place".to_owned()),
    })]);
    let shared = surface(&manager, None);
    let original = Taking::named("original");
    let mut session: Arc<dyn SessionHandle> = original.clone();

    deliver(
        &shared,
        &mut session,
        &caps(&manager),
        &mut Monitor::default(),
        "fix it".to_owned(),
    )
    .await
    .expect("the prompt is delivered");

    assert!(
        shared.app().blocks.iter().any(|block| matches!(
            block,
            Block::Note { kind: NoteKind::Feedback, text } if text == "not a git checkout; working in place"
        )),
        "the note is shown"
    );
    assert_eq!(original.sent(), ["fix it"]);
    assert!(manager.closed().is_empty(), "nothing was closed");
}

/// A placement that failed, as `git worktree add` can, is the prompt's
/// failure and not the surface's: nothing is sent, and the reason is shown.
#[tokio::test]
async fn a_prompt_whose_placement_failed_is_not_sent() {
    let manager = Where::placing(vec![Err(Error::Other(
        "git worktree add failed: disk full".to_owned(),
    ))]);
    let shared = surface(&manager, None);
    let original = Taking::named("original");
    let mut session: Arc<dyn SessionHandle> = original.clone();

    deliver(
        &shared,
        &mut session,
        &caps(&manager),
        &mut Monitor::default(),
        "fix it".to_owned(),
    )
    .await
    .expect("the surface carries on");

    assert!(original.sent().is_empty(), "nothing was sent");
    assert!(
        shared.app().blocks.iter().any(|block| matches!(
            block,
            Block::Failure { problem, .. } if problem == "git worktree add failed: disk full"
        )),
        "the reason is shown"
    );
}

/// The prompt that was held never became a turn, so the failure belongs to
/// no line on screen: the command typed before it still reads as one that ran.
#[tokio::test]
async fn a_held_prompt_leaves_the_line_before_it_marked_as_run() {
    let manager = Where::placing(vec![Err(Error::Other("git failed".to_owned()))]);
    let shared = surface(&manager, None);
    shared.app().slashed("/model a/b");
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");

    deliver(
        &shared,
        &mut session,
        &caps(&manager),
        &mut Monitor::default(),
        "fix it".to_owned(),
    )
    .await
    .expect("the surface carries on");

    assert!(
        matches!(
            shared.app().blocks.first(),
            Some(Block::User { text, ran: true, .. }) if text == "/model a/b"
        ),
        "the command before it keeps its mark"
    );
}

/// The held prompt goes back in the field, so Enter tries it again rather
/// than the person typing it out a second time.
#[tokio::test]
async fn a_held_prompt_is_put_back_in_the_field() {
    let manager = Where::placing(vec![Err(Error::Other("git failed".to_owned()))]);
    let shared = surface(&manager, None);
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");

    deliver(
        &shared,
        &mut session,
        &caps(&manager),
        &mut Monitor::default(),
        "fix it".to_owned(),
    )
    .await
    .expect("the surface carries on");

    assert_eq!(shared.app().input.text(), "fix it");
    assert!(shared.app().queued.is_empty(), "nothing waits to be sent");
}

/// Only the first prompt a session is sent is a question of where it belongs:
/// the ones after it go straight to it.
#[tokio::test]
async fn a_second_prompt_is_sent_without_asking_again() {
    let manager = Arc::new(Where::default());
    let shared = surface(&manager, None);
    let original = Taking::named("original");
    let mut session: Arc<dyn SessionHandle> = original.clone();

    for line in ["one", "two"] {
        deliver(
            &shared,
            &mut session,
            &caps(&manager),
            &mut Monitor::default(),
            line.to_owned(),
        )
        .await
        .expect("the prompt is delivered");
    }

    assert_eq!(manager.asked(), 1);
    assert_eq!(original.sent(), ["one", "two"]);
}

/// A placement that failed settled nothing, so the next prompt asks again:
/// the manager keeps the session waiting for a worktree it could not make.
#[tokio::test]
async fn a_prompt_after_a_failed_placement_asks_again() {
    let replacement = Taking::named("replacement");
    let manager = Where::placing(vec![
        Err(Error::Other("git failed".to_owned())),
        moved(Arc::clone(&replacement), "working in a new worktree", &[]),
    ]);
    let shared = surface(&manager, None);
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");

    for _ in 0..2 {
        deliver(
            &shared,
            &mut session,
            &caps(&manager),
            &mut Monitor::default(),
            "fix it".to_owned(),
        )
        .await
        .expect("the surface carries on");
    }

    assert_eq!(manager.asked(), 2);
    assert_eq!(replacement.sent(), ["fix it"]);
}

/// A switch shows another session, whose first prompt is its own question of
/// where it belongs, however many the session before it was sent.
#[tokio::test]
async fn a_switched_to_sessions_first_prompt_asks_again() {
    let manager = Arc::new(Where::default());
    let shared = surface(&manager, None);
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");
    deliver(
        &shared,
        &mut session,
        &caps(&manager),
        &mut Monitor::default(),
        "one".to_owned(),
    )
    .await
    .expect("the prompt is delivered");
    let next = Taking::named("next");
    let _stream = switch(
        &shared,
        &mut session,
        next.clone(),
        Vec::new(),
        &caps(&manager),
        &mut Monitor::default(),
    )
    .await
    .expect("the switch is made");

    deliver(
        &shared,
        &mut session,
        &caps(&manager),
        &mut Monitor::default(),
        "two".to_owned(),
    )
    .await
    .expect("the prompt is delivered");

    assert_eq!(manager.asked(), 2);
    assert_eq!(next.sent(), ["two"]);
}

/// A theme chosen with `/theme` belongs to the process and not to the session
/// it was chosen in: the session a switch puts up is drawn in it, rather than
/// in the colours a new surface starts with.
#[tokio::test]
async fn a_switch_keeps_the_theme_in_force() {
    let manager = Arc::new(Where::default());
    let shared = surface(&manager, None);
    shared.app().set_theme(
        servo_agent_sdk::palette::Theme::builtin("light-high-contrast").expect("a built-in"),
    );
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");
    let _stream = switch(
        &shared,
        &mut session,
        Taking::named("next"),
        Vec::new(),
        &caps(&manager),
        &mut Monitor::default(),
    )
    .await
    .expect("the switch is made");
    assert_eq!(shared.app().palette.theme().name(), "light-high-contrast");
}

/// A session kept in place with nothing to say adds nothing to the transcript.
#[tokio::test]
async fn a_quietly_kept_session_says_nothing_and_takes_the_prompt() {
    let manager = Where::placing(vec![Ok(Placed::Kept { note: None })]);
    let shared = surface(&manager, None);
    let original = Taking::named("original");
    let mut session: Arc<dyn SessionHandle> = original.clone();

    deliver(
        &shared,
        &mut session,
        &caps(&manager),
        &mut Monitor::default(),
        "fix it".to_owned(),
    )
    .await
    .expect("the prompt is delivered");

    assert!(shared.app().blocks.is_empty(), "nothing was said");
    assert_eq!(original.sent(), ["fix it"]);
}

/// Whether the transcript carries `problem` as a failure.
fn says_failed(shared: &Shared, problem: &str) -> bool {
    shared
        .app()
        .blocks
        .iter()
        .any(|block| matches!(block, Block::Failure { problem: said, .. } if said == problem))
}

/// A turn that cannot start yet, as one whose key waits on a locked keychain, does
/// not hold the loop: the prompt is with the session and shown as owed a turn, and
/// the send is left for the loop to hear.
#[tokio::test]
async fn a_prompt_whose_turn_has_not_started_does_not_hold_the_loop() {
    let (start, started) = tokio::sync::oneshot::channel::<()>();
    let original = Taking::answering("original", async move {
        started.await.expect("the test starts the turn");
        Ok(TurnId::new("turn"))
    });
    let manager = Arc::new(Where::default());
    let shared = surface(&manager, None);
    let mut session: Arc<dyn SessionHandle> = original.clone();
    let mut monitor = Monitor::default();

    within(deliver(
        &shared,
        &mut session,
        &caps(&manager),
        &mut monitor,
        "fix it".to_owned(),
    ))
    .await
    .expect("the prompt is delivered");

    assert_eq!(original.sent(), ["fix it"]);
    assert!(shared.app().status.busy(), "a turn is owed");
    assert!(monitor.watching.is_some(), "the turn is watched");
    assert!(monitor.calls.busy(&session));

    start.send(()).expect("the send is still held");
    let sent = within(monitor.calls.next()).await.expect("one send");
    let started = matches!(sent.came, Came::Sent { taken: Ok(()), .. });
    assert!(started, "the turn started");
    assert!(!monitor.calls.busy(&session));
}

/// A turn the session gives up on after taking the prompt is still reported, with
/// what was said about the line's mentions dropped along with it.
#[tokio::test]
async fn a_turn_that_fails_to_start_later_is_reported() {
    let (fail, failed) = tokio::sync::oneshot::channel::<()>();
    let original = Taking::answering("original", async move {
        failed.await.expect("the test fails the turn");
        Err(Error::Other("the log is full".to_owned()))
    });
    let mut session: Arc<dyn SessionHandle> = original;
    let mut attended = attended(&mut session, Signals::none());
    let shared = Arc::clone(&attended.shared);
    shared
        .app()
        .restore_mention_notes("fix it", vec![note("read as text")]);

    attended
        .act(Action::Send("fix it".to_owned()))
        .await
        .expect("nothing is refused yet");
    assert!(!says_failed(&shared, "the log is full"));
    fail.send(()).expect("the send is still held");
    let sent = within(attended.monitor.calls.next()).await;
    attended.land(sent.expect("the failure is heard"));

    assert!(says_failed(&shared, "the log is full"));
    assert!(shared.app().take_mention_notes("fix it").is_empty());
}

/// A session that refuses a prompt outright says so where it was sent, and leaves
/// nothing for the loop to wait on.
#[tokio::test]
async fn a_prompt_refused_at_once_is_reported_at_once() {
    let original = Taking::answering("original", async {
        Err(Error::Other("the session is gone".to_owned()))
    });
    let manager = Arc::new(Where::default());
    let shared = surface(&manager, None);
    let mut session: Arc<dyn SessionHandle> = original;
    let mut monitor = Monitor::default();

    deliver(
        &shared,
        &mut session,
        &caps(&manager),
        &mut monitor,
        "fix it".to_owned(),
    )
    .await
    .expect("the surface carries on");

    assert!(says_failed(&shared, "the session is gone"));
    assert!(!monitor.calls.busy(&session));
    assert!(monitor.watching.is_none(), "there is no turn to watch");
}

/// The prompt is the replacement's turn on screen: it waits in the
/// replacement's queue and status, not in the app the move put away.
#[tokio::test]
async fn a_moved_first_prompt_is_the_replacements_turn_on_screen() {
    let replacement = Taking::named("replacement");
    let manager = Where::placing(vec![moved(replacement, "working in a new worktree", &[])]);
    let shared = surface(&manager, None);
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");

    deliver(
        &shared,
        &mut session,
        &caps(&manager),
        &mut Monitor::default(),
        "fix it".to_owned(),
    )
    .await
    .expect("the prompt is delivered");

    assert_eq!(shared.app().queued, ["fix it"]);
    assert!(shared.app().status.busy(), "the replacement owes a turn");
}

/// What the manager said about opening the replacement is shown the way
/// `/new` shows it, after the note on where the replacement works.
#[tokio::test]
async fn the_warnings_of_a_moved_session_follow_its_note() {
    let replacement = Taking::named("replacement");
    let manager = Where::placing(vec![moved(
        replacement,
        "working in a new worktree",
        &["the sandbox executor changed from `macos` to `none`"],
    )]);
    let shared = surface(&manager, None);
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");

    deliver(
        &shared,
        &mut session,
        &caps(&manager),
        &mut Monitor::default(),
        "fix it".to_owned(),
    )
    .await
    .expect("the prompt is delivered");

    let app = shared.app();
    let said: Vec<&str> = app
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::Note {
                kind: NoteKind::Feedback,
                text,
            } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(said, ["working in a new worktree"]);
    assert!(app.blocks.iter().any(|block| matches!(
        block,
        Block::Warning { message, .. }
            if message == "the sandbox executor changed from `macos` to `none`"
    )));
}

/// A start with nothing asked of it opens a new session in the directory the
/// process runs in, and one that named a session to resume asks for that
/// session instead. The model goes in with the request either way, because a
/// resume applies it before the stored provider is set up: a session whose
/// provider was removed still opens on the model that was named.
#[tokio::test]
async fn a_session_is_created_here_or_resumed_by_the_name_it_was_given() {
    let manager = Where::default();
    let fresh = FrontendStart::default();
    let opened = open(&manager, &fresh, Path::new("/work"))
        .await
        .expect("a new session opens");
    assert!(
        opened.warnings.is_empty(),
        "a new session warns about nothing"
    );
    let created = manager.created();
    assert_eq!(created.len(), 1, "a start that resumed nothing created one");
    assert_eq!(created[0].cwd.as_deref(), Some(Path::new("/work")));
    assert_eq!(
        created[0].model, None,
        "the default model was not overridden"
    );
    assert!(manager.resumed().is_empty(), "nothing was resumed");

    let named = FrontendStart::default()
        .with_resume(Some(ResumeTarget::Id("5a1b".to_owned())))
        .with_model(Some("a/model".to_owned()));
    let opened = open(&manager, &named, Path::new("/work"))
        .await
        .expect("the named session resumes");
    assert_eq!(
        opened.warnings,
        vec![Warning::new(
            "the session was started by a newer build",
            "restart Servo with the newer build before resuming it",
        )],
        "what the manager said about the resume is kept for the surface to show"
    );
    let resumed = manager.resumed();
    assert_eq!(resumed.len(), 1);
    assert_eq!(resumed[0].target, ResumeTarget::Id("5a1b".to_owned()));
    assert_eq!(resumed[0].cwd, PathBuf::from("/work"));
    assert_eq!(resumed[0].model.as_deref(), Some("a/model"));
    assert_eq!(manager.created().len(), 1, "a resume creates nothing");

    let unset = FrontendStart::default().with_resume(Some(ResumeTarget::Latest));
    open(&manager, &unset, Path::new("/work"))
        .await
        .expect("the newest session resumes");
    assert_eq!(
        manager.resumed()[1].model,
        None,
        "a resume that named no model keeps the one it was stored with"
    );
}

/// A session that keeps the prompts it is sent and has no log behind it, as a
/// session that has not run a turn has none: its snapshot says nothing about
/// it, and only the handle can name the directory it works in.
struct Taking {
    id: &'static str,
    /// What the next send is answered with, once it is; at once and well without one.
    answer: std::sync::Mutex<Option<BoxFuture<'static, Result<TurnId>>>>,
    dir: Option<PathBuf>,
    sent: std::sync::Mutex<Vec<String>>,
    steered: std::sync::Mutex<Vec<String>>,
    delivery: std::sync::Mutex<Option<Delivery>>,
    /// Why no steer is taken, when none is.
    refuses: std::sync::Mutex<Option<Error>>,
    /// What a subscription replays before it goes quiet.
    log: Vec<servo_agent_sdk::Event>,
    /// How often the whole history was asked for.
    snapshots: std::sync::atomic::AtomicUsize,
}

impl Taking {
    fn named(id: &'static str) -> Arc<Self> {
        Self::working_in(id, None)
    }

    fn working_in(id: &'static str, dir: Option<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            id,
            answer: std::sync::Mutex::new(None),
            dir,
            sent: std::sync::Mutex::new(Vec::new()),
            steered: std::sync::Mutex::new(Vec::new()),
            delivery: std::sync::Mutex::new(None),
            refuses: std::sync::Mutex::new(None),
            log: Vec::new(),
            snapshots: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    /// A session that answers its first send with `answer`.
    fn answering(
        id: &'static str,
        answer: impl Future<Output = Result<TurnId>> + Send + 'static,
    ) -> Arc<Self> {
        let session = Self::named(id);
        *session.answer.lock().expect("the record is not poisoned") = Some(answer.boxed());
        session
    }

    /// A session whose log says it was created in `cwd`.
    fn created_in(id: &'static str, cwd: &str) -> Arc<Self> {
        let mut session = Self::named(id);
        let created = servo_agent_sdk::Event::committed(
            1,
            "1970-01-01T00:00:00.000Z",
            servo_agent_sdk::CommittedPayload::SessionCreated {
                schema_version: servo_agent_sdk::EVENT_SCHEMA_VERSION,
                session_id: SessionId::new(id),
                parent_id: None,
                depth: 0,
                cwd: cwd.to_owned(),
                model: "m".to_owned(),
                provider: "p".to_owned(),
                api: "chat_completions".to_owned(),
                executor: "host".to_owned(),
                servo_version: "0.0.0".to_owned(),
                plugins: Vec::new(),
                system_prompt_sha256: Sha256Hex::new("0".repeat(64)),
                system_prompt_blob: servo_agent_sdk::BlobRef::new(""),
                reasoning_effort: None,
                forked_from: None,
            },
        );
        Arc::get_mut(&mut session)
            .expect("nothing else holds it yet")
            .log = vec![created];
        session
    }

    /// A session that says a steered input was delivered as `delivery`.
    fn delivering(id: &'static str, delivery: Delivery) -> Arc<Self> {
        let session = Self::named(id);
        *session.delivery.lock().expect("the record is not poisoned") = Some(delivery);
        session
    }

    fn sent(&self) -> Vec<String> {
        self.sent
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    fn steered(&self) -> Vec<String> {
        self.steered
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }
}

#[async_trait]
impl SessionRef for Taking {
    fn id(&self) -> SessionId {
        SessionId::new(self.id)
    }

    fn depth(&self) -> u8 {
        0
    }

    fn cwd(&self) -> Option<PathBuf> {
        self.dir.clone()
    }
}

#[async_trait]
impl SessionOps for Taking {
    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(Error::Other("this session starts no children".into()))
    }
}

#[async_trait]
impl SessionDriver for Taking {
    async fn ask(&self, _task: &str) -> Result<String> {
        Err(Error::Other("this session takes no tasks".into()))
    }

    async fn send(&self, input: servo_agent_sdk::Input) -> Result<TurnId> {
        self.sent
            .lock()
            .expect("the record is not poisoned")
            .push(input.text);
        let answer = self
            .answer
            .lock()
            .expect("the record is not poisoned")
            .take();
        match answer {
            Some(answer) => answer.await,
            None => Ok(TurnId::new("turn")),
        }
    }

    async fn steer(&self, input: servo_agent_sdk::Input) -> Result<Delivery> {
        let refusal = self.refuses.lock().expect("the record is not poisoned");
        if let Some(error) = &*refusal {
            return Err(error.clone());
        }
        self.steered
            .lock()
            .expect("the record is not poisoned")
            .push(input.text);
        Ok(self
            .delivery
            .lock()
            .expect("the record is not poisoned")
            .clone()
            .unwrap_or_else(|| Delivery::Queued(TurnId::new("turn"))))
    }

    async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
        use futures::StreamExt as _;

        let replayed = self.log.clone().into_iter().map(|event| StreamItem::Event {
            event: Box::new(event),
            queued_at_unix_us: None,
        });
        Ok(Box::pin(
            futures::stream::iter(replayed).chain(futures::stream::pending()),
        ))
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        self.snapshots
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(SessionSnapshot::default())
    }

    async fn interrupt(&self) -> Result<()> {
        Ok(())
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        Err(Error::Invalid("no turn has ended here".into()))
    }

    async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
        Err(Error::Other("this session stays on its model".into()))
    }
}

/// A checkout in a scratch directory whose `HEAD` is on `branch`.
fn checkout(name: &str, branch: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "servo-agent-tui-frontend-{name}-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(dir.join(".git")).expect("mkdir");
    std::fs::write(dir.join(".git/HEAD"), format!("ref: refs/heads/{branch}\n")).expect("write");
    dir
}

/// A surface on `manager` with nothing drawn yet, titled on `dir` when given.
fn surface(manager: &Arc<Where>, dir: Option<&Path>) -> Shared {
    let mut app = App::new("a/model".to_owned(), History::at(None));
    if let Some(dir) = dir {
        app.opened(&dir.display().to_string());
    }
    let sessions = Arc::clone(manager) as Arc<dyn servo_agent_sdk::Sessions>;
    let host = servo_agent_sdk::FrontendHost::new(sessions)
        .with_control(Arc::clone(manager) as Arc<dyn servo_agent_sdk::SessionControl>)
        .with_surfaces(Arc::clone(manager) as Arc<dyn servo_agent_sdk::SessionSurfaces>);
    Shared::detached_with(app, host)
}

/// The branch is read from where the session says it works, which is the
/// only place a worktree session's own branch is recorded.
#[test]
fn a_refresh_reads_the_branch_where_the_session_works() {
    let main = checkout("refresh-main", "main");
    let worktree = checkout("refresh-worktree", "servo/fix");
    let shared = surface(&Arc::new(Where::default()), Some(&main));
    let session = Taking::working_in("s", Some(worktree.clone()));

    refresh_branch(&shared, &*session);

    assert_eq!(shared.app().branch.as_deref(), Some("servo/fix"));
    let _ = std::fs::remove_dir_all(&main);
    let _ = std::fs::remove_dir_all(&worktree);
}

/// A handle that cannot name its directory leaves the title's own to read,
/// so a `git switch` there still shows.
#[test]
fn a_refresh_falls_back_to_the_directory_the_title_was_opened_on() {
    let dir = checkout("refresh-fallback", "main");
    let shared = surface(&Arc::new(Where::default()), Some(&dir));
    std::fs::write(dir.join(".git/HEAD"), "ref: refs/heads/feature\n").expect("write");

    refresh_branch(&shared, &*Taking::named("s"));

    assert_eq!(shared.app().branch.as_deref(), Some("feature"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A session that has run no turn has no log to say where it works, so the
/// title is opened on what the handle says: a session just made in a worktree
/// is titled with the worktree and its branch, not the checkout it left.
/// The log a switch replays already says where the session works, so the
/// surface does not ask for a copy of the whole history to read one field of it.
#[tokio::test]
async fn a_switch_reads_the_workspace_from_the_log_it_replays() {
    let manager = Arc::new(Where::default());
    let shared = surface(&manager, None);
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");
    let logged = Taking::created_in("logged", "/work/logged");
    let next: Arc<dyn SessionHandle> = logged.clone();

    let _stream = switch(
        &shared,
        &mut session,
        next,
        Vec::new(),
        &caps(&manager),
        &mut Monitor::default(),
    )
    .await
    .expect("the switch is made");

    assert_eq!(shared.app().cwd, "/work/logged");
    assert_eq!(
        logged.snapshots.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "no snapshot was taken"
    );
}

#[tokio::test]
async fn a_switch_to_a_fresh_session_titles_the_directory_it_works_in() {
    let main = checkout("switch-main", "main");
    let worktree = checkout("switch-worktree", "servo/fix");
    let manager = Arc::new(Where::default());
    *manager
        .presentation
        .lock()
        .expect("the record is not poisoned") = Some(
        servo_agent_sdk::Presentation::default()
            .with_commands(servo_agent_sdk::CommandLevel::Output)
            .with_transcript(servo_agent_sdk::TranscriptVerbosity::Full)
            .with_submit_while_running(servo_agent_sdk::SubmitWhileRunning::default()),
    );
    let shared = surface(&manager, Some(&main));
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");
    let fresh = Taking::working_in("fresh", Some(worktree.clone()));

    let _stream = switch(
        &shared,
        &mut session,
        fresh,
        Vec::new(),
        &caps(&manager),
        &mut Monitor::default(),
    )
    .await
    .expect("the switch is made");

    assert_eq!(shared.app().cwd, worktree.display().to_string());
    assert_eq!(shared.app().branch.as_deref(), Some("servo/fix"));
    // The workspace's presentation applies too, read from where it works.
    assert_eq!(
        shared.app().transcript,
        servo_agent_sdk::TranscriptVerbosity::Full
    );
    let _ = std::fs::remove_dir_all(&main);
    let _ = std::fs::remove_dir_all(&worktree);
}

/// A prompt adornment that counts how many frames drew it.
struct Counting {
    id: &'static str,
    renders: Arc<std::sync::atomic::AtomicUsize>,
}

impl PromptAdornment for Counting {
    fn id(&self) -> &str {
        self.id
    }

    fn slot(&self) -> servo_agent_sdk::PromptAdornmentSlot {
        servo_agent_sdk::PromptAdornmentSlot::AboveLeft
    }

    fn render(
        &self,
        _: &servo_agent_sdk::PromptAdornmentEnv<'_>,
    ) -> Option<Vec<servo_agent_sdk::PromptAdornmentSpan>> {
        self.renders
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Some(vec![servo_agent_sdk::PromptAdornmentSpan::new(
            "counting",
            servo_agent_sdk::palette::Role::Accent,
        )])
    }
}

fn counting(
    id: &'static str,
) -> (
    Arc<dyn PromptAdornment>,
    Arc<std::sync::atomic::AtomicUsize>,
) {
    let renders = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let adornment = Arc::new(Counting {
        id,
        renders: Arc::clone(&renders),
    });
    (adornment, renders)
}

/// A manager that cannot say what a switched-to session should draw leaves
/// the adornments already installed in place rather than clearing them.
#[tokio::test]
async fn a_switch_keeps_prompt_adornments_the_manager_cannot_replace() {
    let manager = Arc::new(Where::default());
    let shared = surface(&manager, None);
    let (original, original_renders) = counting("original");
    shared.replace_prompt_adornments(vec![original]);
    shared.draw().expect("the surface draws");
    assert_eq!(
        original_renders.load(std::sync::atomic::Ordering::SeqCst),
        1
    );

    let mut session: Arc<dyn SessionHandle> = Taking::named("original");
    let next = Taking::named("next");
    let _stream = switch(
        &shared,
        &mut session,
        next,
        Vec::new(),
        &caps(&manager),
        &mut Monitor::default(),
    )
    .await
    .expect("the switch is made");
    shared.draw().expect("the surface draws");
    assert_eq!(
        original_renders.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "the installed adornment is still drawn after a switch that reports none"
    );

    let (replacement, replacement_renders) = counting("replacement");
    *manager
        .adornments
        .lock()
        .expect("the record is not poisoned") = Some(vec![replacement]);
    let mut session: Arc<dyn SessionHandle> = Taking::named("second");
    let last = Taking::named("last");
    let _stream = switch(
        &shared,
        &mut session,
        last,
        Vec::new(),
        &caps(&manager),
        &mut Monitor::default(),
    )
    .await
    .expect("the switch is made");
    shared.draw().expect("the surface draws");
    assert_eq!(
        original_renders.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "the replacement is drawn instead of the old adornment"
    );
    assert_eq!(
        replacement_renders.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "an answer replaces what was installed"
    );
}

/// A command that moves the checkout at `dir` to `feature`, as `/branch` does.
struct Switches {
    dir: PathBuf,
}

#[async_trait]
impl SlashCommand for Switches {
    fn name(&self) -> &str {
        "switch"
    }

    fn summary(&self) -> &str {
        "moves the branch"
    }

    async fn run(
        &self,
        _args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        std::fs::write(self.dir.join(".git/HEAD"), "ref: refs/heads/feature\n")
            .map_err(|error| Error::Other(error.to_string()))
    }
}

/// A command that switched the branch is on the title as soon as it finishes,
/// not after the next turn.
#[tokio::test]
async fn a_command_that_moved_the_branch_shows_the_new_one() {
    let dir = checkout("slash", "main");
    let shared = surface(&Arc::new(Where::default()), Some(&dir));
    shared.replace_slash_commands(vec![entry(Switches { dir: dir.clone() })]);
    let session: Arc<dyn SessionHandle> = Taking::working_in("s", Some(dir.clone()));

    let switched = slash(&shared, &session, "/switch").await;

    assert!(switched.is_none(), "the command opened no other session");
    assert_eq!(shared.app().branch.as_deref(), Some("feature"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A command that does nothing, named for what it is: the surface only has to
/// keep the registry it was handed.
pub(crate) struct Quiet(pub(crate) &'static str);

#[async_trait]
impl SlashCommand for Quiet {
    fn name(&self) -> &str {
        self.0
    }

    fn summary(&self) -> &str {
        "says nothing"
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

/// Registered the way the skills plugin registers a skill's command.
fn skill<T: SlashCommand + 'static>(command: T) -> Arc<SlashCommandEntry> {
    Arc::new(SlashCommandEntry::new(
        Arc::new(command),
        servo_agent_sdk::SlashCommandOptions::default()
            .yielding()
            .with_kind("Skill"),
    ))
}

/// A skill command that submits its loaded instructions, as `/okf` does.
struct Loads(&'static str, &'static str);

#[async_trait]
impl SlashCommand for Loads {
    fn name(&self) -> &str {
        self.0
    }

    fn summary(&self) -> &str {
        "loads a skill"
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        assert!(
            args.is_empty(),
            "an inline skill is loaded without arguments"
        );
        services.submit(format!("<skill name=\"{}\">\n{}\n</skill>", self.0, self.1))
    }
}

/// A skill command that cannot load its file.
pub(crate) struct Unloadable(pub(crate) &'static str);

#[async_trait]
impl SlashCommand for Unloadable {
    fn name(&self) -> &str {
        self.0
    }

    fn summary(&self) -> &str {
        "fails to load"
    }

    async fn run(
        &self,
        _args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        Err(Error::Other("the skill file is missing".to_owned()))
    }
}

/// Every inline skill is loaded in the order it was typed, each keeping the
/// instructions its command submitted for the turn built around them.
#[tokio::test]
async fn inline_skills_load_every_skill_in_order() {
    let shared = surface(&Arc::new(Where::default()), None);
    shared.replace_slash_commands(vec![
        skill(Loads("okf", "follow the format")),
        skill(Loads("review", "check it twice")),
    ]);
    let session: Arc<dyn SessionHandle> = Taking::named("s");

    let turns = inline_skills_loaded(&shared, &session, &["okf".to_owned(), "review".to_owned()])
        .await
        .expect("both skills load");

    assert_eq!(
        turns,
        [
            "<skill name=\"okf\">\nfollow the format\n</skill>",
            "<skill name=\"review\">\ncheck it twice\n</skill>",
        ]
    );
    assert!(shared.take_submitted().is_empty(), "the turns were taken");
}

/// A skill that fails to load sends nothing, and what an earlier skill had
/// submitted is dropped rather than sent as half a prompt.
#[tokio::test]
async fn an_inline_skill_failure_drops_what_earlier_skills_submitted() {
    let shared = surface(&Arc::new(Where::default()), None);
    shared.replace_slash_commands(vec![
        skill(Loads("okf", "follow the format")),
        skill(Unloadable("review")),
    ]);
    let session: Arc<dyn SessionHandle> = Taking::named("s");

    let turns =
        inline_skills_loaded(&shared, &session, &["okf".to_owned(), "review".to_owned()]).await;

    assert!(turns.is_none(), "the prompt sends nothing");
    assert!(
        shared.take_submitted().is_empty(),
        "the first skill's turn is dropped too"
    );
    assert!(
        shared.app().blocks.iter().any(|block| matches!(
            block,
            Block::Failure { problem, .. }
                if problem == "the skill file is missing"
        )),
        "the failing skill says why"
    );
}

/// Naming a skill this build does not have is refused where the line was
/// typed, with no turn sent.
#[tokio::test]
async fn an_inline_unknown_skill_sends_nothing() {
    let shared = surface(&Arc::new(Where::default()), None);
    let session: Arc<dyn SessionHandle> = Taking::named("s");

    let turns = inline_skills_loaded(&shared, &session, &["missing".to_owned()]).await;

    assert!(turns.is_none());
    assert!(shared.take_submitted().is_empty());
    assert!(
        shared.app().blocks.iter().any(|block| matches!(
            block,
            Block::Failure { problem, .. } if problem == "there is no /missing"
        )),
        "the missing skill is named"
    );
}

/// A skill command that submits nothing cannot answer the prompt, so it is
/// reported rather than sending an empty turn.
#[tokio::test]
async fn an_inline_skill_that_submits_nothing_is_refused() {
    let shared = surface(&Arc::new(Where::default()), None);
    shared.replace_slash_commands(vec![entry(Quiet("empty"))]);
    let session: Arc<dyn SessionHandle> = Taking::named("s");

    let turns = inline_skills_loaded(&shared, &session, &["empty".to_owned()]).await;

    assert!(turns.is_none());
    assert!(
        shared.app().blocks.iter().any(|block| matches!(
            block,
            Block::Failure { problem, .. }
                if problem == "/empty loaded but sent nothing to answer"
        )),
        "the empty skill is named"
    );
}

/// The surface names itself for the build that registered it, and the commands
/// it was handed are the registry it keeps: a second install is a second build
/// of the registry, which is a bug in whoever installed it.
#[test]
fn the_surface_names_itself_and_keeps_the_first_commands_it_was_given() {
    let frontend = Interactive::default();
    assert_eq!(frontend.id(), "tui", "the build names the surface it shows");
    assert!(
        format!("{frontend:?}").contains("commands: None"),
        "a surface that has been handed nothing says so"
    );
    frontend.install(vec![entry(Quiet("one"))]);
    assert!(
        format!("{frontend:?}").contains("commands: Some(1)"),
        "what it was handed is what it reports"
    );
    frontend.install(vec![entry(Quiet("two")), entry(Quiet("three"))]);
    assert_eq!(
        frontend.commands.get().map(Vec::len),
        Some(1),
        "the first registry is the one it keeps, because a session may already be running against it"
    );
}

/// What a whole surface ends with, on a manager that says how its project settles.
async fn run_on(manager: &Arc<Where>) -> Result<u8> {
    let host = FrontendHost::new(Arc::clone(manager) as Arc<dyn Sessions>)
        .with_control(Arc::clone(manager) as Arc<dyn SessionControl>);
    let terminal = Taken {
        screen: crate::terminal::Screen::untaken(),
        terminal: crate::surface::nowhere(),
        keys: Some(futures::stream::pending().boxed()),
    };
    Interactive::default()
        .run_on(
            Ok(terminal),
            host,
            FrontendStart::default(),
            Arc::new(Signals::none()),
        )
        .await
}

/// The host knows what to say about its own error, so it has to come back as it was.
#[tokio::test]
async fn a_project_that_cannot_be_settled_ends_the_surface_with_that_error() {
    let broken = Error::Other("the config is not JSON (fix it)".to_owned());
    let manager = Where::starting(Err(broken.clone()));

    assert_eq!(run_on(&manager).await, Err(broken));
    assert!(manager.created().is_empty(), "no session was opened");
}

#[tokio::test]
async fn a_project_that_settles_as_a_stop_ends_the_surface_without_a_session() {
    let manager = Where::starting(Ok(StartupStep::Ready(StartupAnswer::stop())));

    assert_eq!(run_on(&manager).await, Ok(0));
    assert!(manager.created().is_empty(), "no session was opened");
}

/// A session that opened and cannot be shown is not left open.
#[tokio::test]
async fn a_session_whose_log_cannot_be_read_is_closed() {
    let manager = Arc::new(Where::default());

    assert!(run_on(&manager).await.is_err());
    assert_eq!(manager.created().len(), 1);
    assert_eq!(manager.closed(), [Finished::quiet().id()]);
}

/// A command that keeps its line off the screen, as `/btw` does.
struct Unseen;

#[async_trait]
impl SlashCommand for Unseen {
    fn name(&self) -> &str {
        "unseen"
    }

    fn summary(&self) -> &str {
        "keeps its line off the screen"
    }

    fn echoed(&self) -> bool {
        false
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

/// The line of a command that keeps it off the screen is remembered and not
/// shown; every other line, one that names no command included, is shown as it
/// always was.
#[test]
fn a_command_line_is_echoed_unless_its_command_keeps_it_off_the_screen() {
    let shared = surface(&Arc::new(Where::default()), None);
    shared.replace_slash_commands(vec![entry(Unseen), entry(Quiet("seen"))]);

    echo(&shared, "/unseen what was that");
    assert!(shared.app().blocks.is_empty(), "nothing is shown");
    echo(&shared, "/seen");
    echo(&shared, "/nonesuch");

    let shown: Vec<String> = shared
        .app()
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::User { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(shown, ["/seen", "/nonesuch"]);
    assert_eq!(
        shared.app().history.entries(),
        ["/unseen what was that", "/seen", "/nonesuch"]
    );
}

/// A command that floats a box and returns, as `/btw` does.
struct Floats {
    reply: std::sync::Mutex<Option<futures::future::BoxFuture<'static, Result<String>>>>,
}

impl Floats {
    fn with(reply: futures::future::BoxFuture<'static, Result<String>>) -> Arc<Self> {
        Arc::new(Self {
            reply: std::sync::Mutex::new(Some(reply)),
        })
    }
}

#[async_trait]
impl SlashCommand for Floats {
    fn name(&self) -> &str {
        "float"
    }

    fn summary(&self) -> &str {
        "floats a box"
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let reply = self
            .reply
            .lock()
            .expect("the record is not poisoned")
            .take()
            .expect("run once");
        services.aside("btw", reply).await
    }
}

/// `what`, failing the test rather than hanging it when the loop would have
/// waited for something that is not coming.
async fn within<T>(what: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(2), what)
        .await
        .expect("the loop would have waited for ever")
}

/// A reply that lands when the test says so.
fn arriving() -> (
    tokio::sync::oneshot::Sender<Result<String>>,
    futures::future::BoxFuture<'static, Result<String>>,
) {
    let (send, receive) = tokio::sync::oneshot::channel();
    let reply = Box::pin(async move {
        receive
            .await
            .unwrap_or_else(|_| Err(Error::Other("nothing was sent".to_owned())))
    });
    (send, reply)
}

/// A surface with the `/float` command installed, and a session to run it on.
fn floating(
    reply: futures::future::BoxFuture<'static, Result<String>>,
) -> (Shared, Arc<dyn SessionHandle>) {
    let shared = surface(&Arc::new(Where::default()), None);
    shared.replace_slash_commands(vec![Arc::new(SlashCommandEntry::ordinary(Floats::with(
        reply,
    )))]);
    (shared, Taking::named("s"))
}

/// A command that cannot be cancelled still lets the screen tick: the loop is
/// not reading keys, but the frame keeps moving while the command blocks.
#[tokio::test]
async fn a_non_cancellable_command_keeps_the_screen_ticking() {
    struct Holding {
        release: std::sync::Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
        started: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl SlashCommand for Holding {
        fn name(&self) -> &str {
            "hold"
        }

        fn summary(&self) -> &str {
            "holds the screen for a tick"
        }

        async fn run(
            &self,
            _args: &str,
            _services: &dyn FrontendServices,
            _session: Arc<dyn SessionHandle>,
        ) -> Result<()> {
            let release = self
                .release
                .lock()
                .expect("the record is not poisoned")
                .take()
                .expect("run once");
            self.started.notify_one();
            release.await.expect("the test lets go");
            Ok(())
        }
    }

    struct Blocked(Arc<std::sync::atomic::AtomicBool>);

    impl servo_agent_sdk::StatusContribution for Blocked {
        fn id(&self) -> &'static str {
            "blocked"
        }

        fn status(&self) -> Option<String> {
            self.0
                .load(std::sync::atomic::Ordering::SeqCst)
                .then(|| "Waiting for OS Keychain...".to_owned())
        }
    }

    let waiting = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let shared = surface(&Arc::new(Where::default()), None);
    shared.set_statuses(vec![Arc::new(Blocked(Arc::clone(&waiting)))]);
    let started = Arc::new(tokio::sync::Notify::new());
    let (release, held) = tokio::sync::oneshot::channel();
    shared.replace_slash_commands(vec![entry(Holding {
        release: std::sync::Mutex::new(Some(held)),
        started: Arc::clone(&started),
    })]);
    let session: Arc<dyn SessionHandle> = Taking::named("s");
    let before = shared.app().ticks;
    let run = slash_while_running(&shared, &session, "/hold");
    let probe = async {
        started.notified().await;
        tokio::time::sleep(Duration::from_millis(190)).await;
        let ticks = shared.app().ticks;
        let blocked = shared.app().plugin_status.is_some();
        waiting.store(false, std::sync::atomic::Ordering::SeqCst);
        release.send(()).expect("the command is waiting");
        (ticks, blocked)
    };
    let (finished, (ticks, blocked)) = tokio::join!(run, probe);
    assert!(finished.is_none(), "it asked for no session switch");
    assert!(blocked, "the keychain wait was sampled onto the frame");
    assert!(
        shared.app().plugin_status.is_none(),
        "the frame drops the wait once the store answers"
    );
    assert!(
        ticks >= before.wrapping_add(2),
        "the clock advanced while the command blocked: before={before}, ticks={ticks}"
    );
}

/// A command that floats a box is back in the loop at once, with the box up and
/// pending: the loop's `select` is awaiting it, so a command that waited for its
/// reply would stop the session's events being read.
#[tokio::test]
async fn a_command_that_floats_a_box_returns_to_the_loop_at_once() {
    let (shared, session) = floating(Box::pin(std::future::pending()));

    let ran = tokio::time::timeout(
        Duration::from_secs(2),
        slash(&shared, &session, "/float what is a mutex"),
    )
    .await
    .expect("the command did not wait for its reply");

    assert!(ran.is_none(), "it opened no other session");
    let app = shared.app();
    assert_eq!(
        app.aside.as_ref().map(|open| open.title.as_str()),
        Some("btw")
    );
    assert!(
        app.blocks
            .iter()
            .all(|block| !matches!(block, Block::Output(_))),
        "the box is not a block"
    );
}

/// The loop takes the parked reply into its own hands, once, and holds it while
/// a box is waiting on it.
#[tokio::test]
async fn the_loop_takes_the_reply_a_command_floated() {
    let (shared, session) = floating(Box::pin(std::future::pending()));
    let mut reply = Reply::default();
    assert!(
        !reply.is_waiting(),
        "nothing is out before a command floats one"
    );

    slash(&shared, &session, "/float").await;
    reply.follow(&shared);

    assert!(reply.is_waiting());
    assert!(
        shared.take_aside().is_none(),
        "it is the loop's, not the slot's"
    );
}

/// While the reply is out, the session's events are still read, folded and
/// drawn, with the box over them: the one thing the box exists to allow.
#[tokio::test]
async fn a_turn_keeps_drawing_behind_a_pending_box() {
    let (send, reply) = arriving();
    let (shared, session) = floating(reply);
    let mut waiting = Reply::default();
    slash(&shared, &session, "/float").await;
    waiting.follow(&shared);
    let mut stream: EventStream =
        Box::pin(futures::stream::iter(vec![started("t1")]).chain(futures::stream::pending()));

    // The loop's two arms, as it polls them: the session's stream and the reply.
    within(async {
        tokio::select! {
            item = stream.next() => shared.fold(item.expect("the session wrote an event")),
            _ = waiting.landed(), if waiting.is_waiting() => panic!("the reply had not landed"),
        }
    })
    .await;

    assert!(shared.app().status.busy(), "the turn was folded");
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).expect("a buffer");
    terminal
        .draw(|frame| {
            crate::view::draw(frame, &crate::view::View::from(&*shared.app()));
        })
        .expect("the frame renders");
    let screen: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(screen.contains("btw"), "the box is over the turn");
    assert!(
        screen.contains("Working") || screen.contains("Thinking"),
        "{screen}"
    );
    assert!(waiting.is_waiting(), "and the reply is still out");
    drop(send);
}

/// The reply that lands is shown in the box, and the loop has nothing more to
/// wait for.
#[tokio::test]
async fn the_reply_that_lands_is_shown_in_the_box() {
    let (send, reply) = arriving();
    let (shared, session) = floating(reply);
    let mut waiting = Reply::default();
    slash(&shared, &session, "/float").await;
    waiting.follow(&shared);
    let mut stream: EventStream = Box::pin(futures::stream::pending());

    send.send(Ok("because it is lazy".to_owned()))
        .expect("the loop is waiting");
    within(async {
        tokio::select! {
            _ = stream.next() => panic!("the session had nothing to say"),
            landed = waiting.landed(), if waiting.is_waiting() => shared.app().landed(landed),
        }
    })
    .await;

    assert_eq!(
        shared.app().aside.as_ref().map(|open| open.state.clone()),
        Some(crate::aside::State::Answered(
            "because it is lazy".to_owned()
        ))
    );
    assert!(
        !waiting.is_waiting(),
        "a reply that landed is not waited on again"
    );
}

/// A reply that fails is shown as the failure in the box, and the surface
/// carries on.
#[tokio::test]
async fn a_reply_that_fails_is_shown_as_the_failure() {
    let (send, reply) = arriving();
    let (shared, session) = floating(reply);
    let mut waiting = Reply::default();
    slash(&shared, &session, "/float").await;
    waiting.follow(&shared);

    send.send(Err(Error::Other("no route".to_owned())))
        .expect("the loop is waiting");
    let landed = within(waiting.landed()).await;
    shared.app().landed(landed);

    assert!(matches!(
        shared.app().aside.as_ref().map(|open| open.state.clone()),
        Some(crate::aside::State::Failed { problem, .. }) if problem == "no route"
    ));
}

/// Closing the box before the reply lands drops the reply, which is what stops
/// the work behind it.
#[tokio::test]
async fn closing_the_box_drops_the_reply() {
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let held = Dropped(Arc::clone(&dropped));
    let (shared, session) = floating(Box::pin(async move {
        let _held = held;
        std::future::pending().await
    }));
    let mut waiting = Reply::default();
    slash(&shared, &session, "/float").await;
    waiting.follow(&shared);
    let was = || dropped.load(std::sync::atomic::Ordering::SeqCst);
    assert!(!was(), "the reply is out while the box is up");

    shared
        .app()
        .key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    waiting.follow(&shared);

    assert!(was(), "the work behind the box was dropped with it");
    assert!(!waiting.is_waiting());
}

/// A second box replaces the first, and the first one's reply is dropped as the
/// loop takes the second's.
#[tokio::test]
async fn a_second_box_takes_over_from_the_first_reply() {
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let held = Dropped(Arc::clone(&dropped));
    let (shared, session) = floating(Box::pin(async move {
        let _held = held;
        std::future::pending().await
    }));
    let mut waiting = Reply::default();
    slash(&shared, &session, "/float").await;
    waiting.follow(&shared);

    shared.replace_slash_commands(vec![Arc::new(SlashCommandEntry::ordinary(Floats::with(
        Box::pin(std::future::pending()),
    )))]);
    slash(&shared, &session, "/float").await;
    waiting.follow(&shared);

    assert!(
        dropped.load(std::sync::atomic::Ordering::SeqCst),
        "the old reply is gone"
    );
    assert!(waiting.is_waiting(), "the new one is out");
}

/// Showing another session drops the box with the app it was in, and the reply
/// it was waiting on goes with it.
#[tokio::test]
async fn a_session_switch_drops_the_reply() {
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let held = Dropped(Arc::clone(&dropped));
    let (shared, session) = floating(Box::pin(async move {
        let _held = held;
        std::future::pending().await
    }));
    let mut waiting = Reply::default();
    slash(&shared, &session, "/float").await;
    waiting.follow(&shared);

    shared.replace(App::new("b/model".to_owned(), History::at(None)));
    waiting.follow(&shared);

    assert!(dropped.load(std::sync::atomic::Ordering::SeqCst));
    assert!(!waiting.is_waiting());
}

/// With no reply out there is nothing to wait for, so the arm that polls the
/// reply stays out of the loop's way.
#[tokio::test]
async fn a_loop_with_no_reply_out_waits_on_nothing() {
    let mut waiting = Reply::default();
    assert!(!waiting.is_waiting());
    assert!(
        waiting.landed().now_or_never().is_none(),
        "it never resolves"
    );
}

#[tokio::test]
async fn switching_to_a_new_session_opens_it_as_asked_and_parks_it_for_the_loop() {
    let manager = Arc::new(Where::default());
    let shared = surface(&manager, None);

    let switched = shared
        .switch_to(SwitchTo::New(
            NewSession::default()
                .with_cwd("/work")
                .with_worktree(Some("feature".to_owned())),
        ))
        .await
        .expect("the manager opens it");

    let created = manager.created.lock().expect("the record is not poisoned");
    assert_eq!(created[0].cwd.as_deref(), Some(Path::new("/work")));
    assert_eq!(
        created[0].worktree,
        WorktreeChoice::New(Some("feature".to_owned()))
    );
    let next = shared.take_switch().expect("the loop shows it next");
    assert_eq!(switched.id, next.id());
    assert_eq!(switched.cwd, next.cwd());
}

#[tokio::test]
async fn switching_to_a_stored_session_resumes_it_by_id_and_says_its_warnings() {
    let manager = Arc::new(Where::default());
    let shared = surface(&manager, None);

    shared
        .switch_to(SwitchTo::Stored(StoredSession::new("01J")))
        .await
        .expect("the manager resumes it");

    let resumed = manager.resumed.lock().expect("the record is not poisoned");
    assert_eq!(resumed[0].target, ResumeTarget::Id("01J".to_owned()));
    assert_eq!(
        resumed[0].cwd,
        std::env::current_dir().expect("a directory")
    );
    assert!(
        shared.app().blocks.iter().any(|block| matches!(
            block,
            Block::Warning { message, .. }
                if message == "the session was started by a newer build"
        )),
        "the surface says what the session was opened with"
    );
}

/// A command can ask twice. Only the last session is shown, so the one before
/// it is closed rather than left open with nothing that will ever close it.
#[tokio::test]
async fn a_second_switch_closes_the_session_the_first_one_opened() {
    let manager = Arc::new(Where::default());
    let shared = surface(&manager, None);

    let first = shared
        .switch_to(SwitchTo::New(NewSession::default()))
        .await
        .expect("it opens");
    shared
        .switch_to(SwitchTo::New(NewSession::default()))
        .await
        .expect("it opens");

    assert_eq!(
        *manager.closed.lock().expect("the record is not poisoned"),
        [first.id]
    );
    assert!(shared.take_switch().is_some());
}

/// A command that asks for a session and then waits to be cancelled.
struct Stalls;

#[async_trait]
impl SlashCommand for Stalls {
    fn name(&self) -> &str {
        "stall"
    }

    fn summary(&self) -> &str {
        "opens a session and never finishes"
    }

    fn cancellable(&self) -> bool {
        true
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        services
            .switch_to(SwitchTo::New(NewSession::default()))
            .await?;
        std::future::pending().await
    }
}

#[tokio::test]
async fn cancelling_a_command_closes_the_session_it_opened() {
    let manager = Arc::new(Where::default());
    let shared = surface(&manager, None);
    shared.replace_slash_commands(vec![entry(Stalls)]);
    let session: Arc<dyn SessionHandle> = Taking::named("s");

    let ran = slash_cancellable(&shared, &session, "/stall", &Signals::raised()).await;

    assert!(ran.is_none());
    assert_eq!(
        manager
            .closed
            .lock()
            .expect("the record is not poisoned")
            .len(),
        1,
        "the session nothing will show is closed"
    );
    assert!(
        shared.take_switch().is_none(),
        "the next command must not move to it"
    );
}

/// A manager that creates a worktree off the async thread cannot be stopped
/// half way, so a cancel key is not taken while a session is being opened.
#[tokio::test]
async fn a_surface_says_it_is_opening_a_session_until_the_manager_answers() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let manager = Arc::new(Where {
        gate: Some(Arc::clone(&gate)),
        ..Where::default()
    });
    let shared = surface(&manager, None);
    assert!(!shared.opening());

    let open = shared.switch_to(SwitchTo::New(NewSession::default()));
    let watch = async {
        tokio::task::yield_now().await;
        let during = shared.opening();
        gate.notify_one();
        during
    };
    let (opened, during) = tokio::join!(open, watch);

    opened.expect("it opens");
    assert!(during);
    assert!(!shared.opening());
}

/// A session that is already open may hold a new worktree, which closing it
/// would leave behind with nothing pointing at it. It is shown instead.
#[tokio::test]
async fn a_command_cancelled_after_it_opened_a_session_shows_that_session() {
    let manager = Arc::new(Where::default());
    let shared = surface(&manager, None);
    let before = shared.app().blocks.len();
    let switched = shared
        .switch_to(SwitchTo::New(NewSession::default()))
        .await
        .expect("it opens");

    let (next, said) = cancelled(&shared, "stall", before, false)
        .await
        .expect("the session is shown");

    assert_eq!(next.id(), switched.id);
    assert!(
        said.iter().any(|block| matches!(
            block,
            Block::Output(text) | Block::Note { text, .. }
                if text.contains("cancelled")
        )),
        "the move says why"
    );
    assert!(
        manager
            .closed
            .lock()
            .expect("the record is not poisoned")
            .is_empty()
    );
}

use crate::agents::fake::{FakeTree, agent};
use servo_agent_sdk::{AgentInfo, AgentState};
use std::sync::atomic::Ordering;

/// The loop's state over `session`, with nothing to read keys from.
fn attended(session: &mut Arc<dyn SessionHandle>, signals: Signals) -> Attended<'_> {
    let manager = Arc::new(Where::default());
    Attended {
        shared: Arc::new(surface(&manager, None)),
        session,
        caps: caps(&manager),
        signals: Arc::new(signals),
        stream: Box::pin(futures::stream::pending()),
        monitor: Monitor::default(),
        reply: Reply::default(),
        agents: crate::agents::Watch::default(),
        offers: Offers::default(),
        leaving: None,
        dirty: false,
        arrived: false,
        resized: false,
    }
}

/// Answer a person who asked to leave as the loop does, for as long as it takes to.
async fn decided(attended: &mut Attended<'_>) {
    attended.answer_leaving();
    while attended.leaving.is_some() {
        tokio::time::sleep(TICK).await;
        attended.answer_leaving();
    }
}

/// What the surface did with a person who asked to leave.
fn asked_about(attended: &Attended<'_>) -> Option<String> {
    let app = attended.shared.app();
    assert_eq!(
        app.quit,
        app.leaving.is_none(),
        "it left or it asked, one of the two"
    );
    app.leaving
        .as_ref()
        .map(|leaving| leaving.question.question.clone())
}

fn working(count: usize) -> Vec<AgentInfo> {
    (1..=count)
        .map(|id| agent(&id.to_string(), "worker", AgentState::Running))
        .collect()
}

/// Every mix of what can be going asks and names just that, and nothing going leaves
/// at once. `/quit` and an idle Ctrl+C are one way out.
#[tokio::test(start_paused = true)]
async fn leaving_asks_exactly_when_something_is_going() {
    for (turn, agents, jobs, said) in [
        (false, 0, 0, None),
        (true, 0, 0, Some("Still running: 1 turn")),
        (false, 2, 0, Some("Still running: 2 agents")),
        (false, 0, 1, Some("Still running: 1 job")),
        (true, 1, 0, Some("Still running: 1 turn, 1 agent")),
        (true, 0, 2, Some("Still running: 1 turn, 2 jobs")),
        (false, 1, 1, Some("Still running: 1 agent, 1 job")),
        (true, 2, 1, Some("Still running: 1 turn, 2 agents, 1 job")),
    ] {
        let tree = FakeTree::of(working(agents));
        tree.turn.send_replace(turn);
        tree.jobs.store(jobs, Ordering::SeqCst);
        for by_command in [false, true] {
            let mut session: Arc<dyn SessionHandle> = tree.clone();
            let mut attended = attended(&mut session, Signals::none());
            match by_command {
                true => attended.shared.quit(),
                false => attended.act(Action::Quit).await.expect("taken"),
            }
            assert!(!attended.shared.app().quit, "the loop answers, not the key");
            decided(&mut attended).await;
            assert_eq!(asked_about(&attended).as_deref(), said);
        }
    }
}

/// An agent waiting for a slot is work a person asked for as much as one that has it.
#[tokio::test(start_paused = true)]
async fn a_queued_agent_is_something_to_ask_about() {
    let mut session: Arc<dyn SessionHandle> =
        FakeTree::of([agent("1", "late", AgentState::Queued)]);
    let mut attended = attended(&mut session, Signals::none());
    attended.shared.quit();
    decided(&mut attended).await;
    assert_eq!(
        asked_about(&attended).as_deref(),
        Some("Still running: 1 agent")
    );
}

/// A command the person ran with `!` is no turn, and is named as what it is.
#[tokio::test(start_paused = true)]
async fn a_shell_command_is_named_as_a_command() {
    let tree = FakeTree::of([]);
    tree.turn.send_replace(true);
    let mut session: Arc<dyn SessionHandle> = tree;
    let mut attended = attended(&mut session, Signals::none());
    attended.shared.app().person = Some(servo_agent_sdk::CallId::new("call"));
    attended.shared.quit();
    decided(&mut attended).await;
    assert_eq!(
        asked_about(&attended).as_deref(),
        Some("Still running: 1 command")
    );
}

/// Nobody is there to answer a question a signal would raise, whatever is going, and
/// one that arrives over the question leaves too.
#[tokio::test(start_paused = true)]
async fn a_signal_leaves_without_asking() {
    let tree = FakeTree::of(working(2));
    tree.turn.send_replace(true);
    tree.jobs.store(1, Ordering::SeqCst);
    let mut session: Arc<dyn SessionHandle> = tree;
    let mut attended = attended(&mut session, Signals::raised());
    attended.shared.quit();
    decided(&mut attended).await;
    assert!(attended.shared.app().quit);
    assert!(attended.shared.app().leaving.is_none());
}

/// The count under the question is live, and once nothing is left there is nothing to
/// ask about: the person already said they want to leave.
#[tokio::test(start_paused = true)]
async fn work_that_ends_under_the_question_answers_it() {
    let tree = FakeTree::of(working(2));
    let mut session: Arc<dyn SessionHandle> = tree.clone();
    let mut attended = attended(&mut session, Signals::none());
    attended.shared.quit();
    decided(&mut attended).await;
    attended.dirty = false;
    attended.tick();

    tree.get("1").end(AgentState::Finished);
    attended.tick();
    assert!(attended.dirty, "the new count is drawn");
    assert_eq!(
        asked_about(&attended).as_deref(),
        Some("Still running: 1 agent")
    );

    // The last answer starts a turn, which is still something going.
    tree.turn.send_replace(true);
    tree.get("2").end(AgentState::Finished);
    attended.tick();
    assert_eq!(
        asked_about(&attended).as_deref(),
        Some("Still running: 1 turn")
    );
    tree.turn.send_replace(false);
    attended.tick();
    assert!(attended.shared.app().quit);
}

/// Nothing is counted down for a person who never asked to leave.
#[tokio::test(start_paused = true)]
async fn work_that_ends_with_no_question_up_leaves_nothing() {
    let tree = FakeTree::of(working(1));
    let mut session: Arc<dyn SessionHandle> = tree.clone();
    let mut attended = attended(&mut session, Signals::none());
    attended.tick();
    assert_eq!(attended.shared.app().live_agents, 1);
    tree.get("1").end(AgentState::Finished);
    attended.tick();
    assert_eq!(attended.shared.app().live_agents, 0);
    assert!(!attended.shared.app().quit);
}

/// Bare `/agents` is the surface's screen, with or without the plugin whose command it
/// is; anything after it is that command's.
#[tokio::test(start_paused = true)]
async fn agents_with_nothing_after_it_opens_the_screen() {
    let tree = FakeTree::of(working(1));
    let mut session: Arc<dyn SessionHandle> = tree;
    let mut attended = attended(&mut session, Signals::none());
    attended
        .act(Action::Slash("/agents".to_owned()))
        .await
        .expect("it opens");
    assert!(attended.shared.app().agents.is_some());

    // The loop keeps it: the list arrives, and what a key asks of an agent is done
    // without the key waiting for it.
    attended
        .agents
        .follow(&attended.shared.app(), attended.session);
    let news = within(attended.agents.next()).await;
    assert!(attended.agents.heard(&mut attended.shared.app(), news));
    let ask = {
        let mut app = attended.shared.app();
        let press = |app: &mut App, code| app.key(KeyEvent::new(code, KeyModifiers::NONE));
        press(&mut app, KeyCode::Char('x'));
        press(&mut app, KeyCode::Enter)
    };
    assert!(matches!(ask, Action::Agents(_)));
    attended.act(ask).await.expect("asked");
    let news = within(attended.agents.next()).await;
    assert!(attended.agents.heard(&mut attended.shared.app(), news));

    attended.shared.app().agents = None;
    attended
        .act(Action::Slash("/agents list".to_owned()))
        .await
        .expect("said");
    let app = attended.shared.app();
    assert!(app.agents.is_none(), "the command's, not the screen's");
    assert!(
        matches!(app.blocks.last(), Some(Block::Failure { problem, .. }) if problem == "there is no /agents"),
        "and this build has no such command"
    );
}

/// How a command that says it is compacting goes on.
#[derive(Clone, Copy)]
pub(crate) enum Goes {
    /// To the end.
    Through,
    /// Nowhere: it waits to be cancelled.
    Waits,
    /// To its outcome, and then waits on something else.
    OnAfterwards,
    /// To a return with no word of how the compaction went.
    Silent,
    /// To a compaction that failed, which is said and is no error of the command's.
    Fails,
}

pub(crate) struct Compacts(pub(crate) Goes);

#[async_trait]
impl SlashCommand for Compacts {
    fn name(&self) -> &str {
        "compact"
    }

    fn summary(&self) -> &str {
        "compacts"
    }

    fn cancellable(&self) -> bool {
        true
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let kind = servo_agent_sdk::NoticeKind::Compaction;
        services.progress(kind.clone(), "Compaction is running...");
        match self.0 {
            Goes::Waits => std::future::pending::<()>().await,
            Goes::Silent => return Ok(()),
            Goes::Fails => {
                services.warn(&Warning::new("compaction failed", "retry /compact"));
                return Ok(());
            }
            Goes::Through | Goes::OnAfterwards => {}
        }
        services.notice(kind, "Compaction complete");
        if matches!(self.0, Goes::OnAfterwards) {
            std::future::pending::<()>().await;
        }
        Ok(())
    }
}

/// Nothing is left on screen but how it went: no line about the command running, and
/// the key that cancels it is taught only while it does.
#[tokio::test]
async fn a_cancellable_command_leaves_only_what_it_came_to() {
    for (goes, said) in [
        (Goes::Through, "Compaction complete"),
        (Goes::Waits, "Compaction cancelled; nothing was changed."),
        (Goes::Silent, "Compaction stopped before it finished."),
    ] {
        let shared = surface(&Arc::new(Where::default()), None);
        shared.replace_slash_commands(vec![entry(Compacts(goes))]);
        let session: Arc<dyn SessionHandle> = Taking::named("s");

        slash_cancellable(&shared, &session, "/compact", &Signals::raised()).await;

        let app = shared.app();
        let [Block::Note { text, .. }] = &app.blocks[..] else {
            panic!("one line, not {}", app.blocks.len());
        };
        assert_eq!(text, said);
        assert!(!app.cancellable, "the command is over");
    }
}

/// Once it has said what it did, a cancel cannot claim that nothing was changed.
#[tokio::test]
async fn cancelling_a_command_that_said_what_it_did_does_not_deny_it() {
    let shared = surface(&Arc::new(Where::default()), None);
    shared.replace_slash_commands(vec![entry(Compacts(Goes::OnAfterwards))]);
    let session: Arc<dyn SessionHandle> = Taking::named("s");

    slash_cancellable(&shared, &session, "/compact", &Signals::raised()).await;

    let app = shared.app();
    let said: Vec<&str> = app
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::Note { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        said,
        [
            "Compaction complete",
            "/compact was cancelled; what it had already said stands"
        ]
    );
}

/// A command with nothing of its own to say still says that it was cancelled.
#[tokio::test]
async fn a_cancelled_command_that_showed_no_progress_is_named() {
    let shared = surface(&Arc::new(Where::default()), None);

    cancelled(&shared, "stall", 0, false).await;

    let app = shared.app();
    let [Block::Note { text, .. }] = &app.blocks[..] else {
        panic!("one line, not {}", app.blocks.len());
    };
    assert_eq!(text, "/stall was cancelled; nothing was changed");
}

/// A command that records that it ran.
struct Runs(Arc<std::sync::atomic::AtomicBool>);

#[async_trait]
impl SlashCommand for Runs {
    fn name(&self) -> &str {
        "runs"
    }

    fn summary(&self) -> &str {
        "records that it ran"
    }

    fn echoed(&self) -> bool {
        false
    }

    async fn run(
        &self,
        _args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
}

/// `--help` prints the command's page under the line that asked, and the command
/// itself does not run, even one that keeps its line off the screen otherwise.
#[tokio::test]
async fn a_help_flag_prints_the_page_instead_of_running_the_command() {
    let shared = surface(&Arc::new(Where::default()), None);
    let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
    shared.replace_slash_commands(vec![entry(Runs(Arc::clone(&ran)))]);
    let session = Taking::named("s") as Arc<dyn SessionHandle>;

    echo(&shared, "/runs -h");
    slash(&shared, &session, "/runs -h").await;

    assert!(!ran.load(std::sync::atomic::Ordering::SeqCst));
    let app = shared.app();
    assert!(
        matches!(
            &app.blocks[..],
            [Block::User { text, .. }, Block::Output(page)]
                if text == "/runs -h" && page.starts_with("**`/runs`**")
        ),
        "{:?}",
        app.blocks.len()
    );
}

/// What takes a moment says so, and the row clears when it is over, so an idle
/// surface is not left claiming to be busy.
#[tokio::test]
async fn a_wait_long_enough_to_notice_is_named_and_then_cleared() {
    let shared = surface(&Arc::new(Where::default()), None);
    let seen = attending(&shared, "Running /new", async {
        tokio::time::sleep(NOTICE + Duration::from_millis(150)).await;
        shared.app().activity.clone()
    })
    .await;
    assert_eq!(seen.as_deref(), Some("Running /new"));
    assert_eq!(shared.app().activity, None);
    assert_eq!(shared.app().status, crate::app::Status::Idle);
}

/// A command that answers at once never flashes a row.
#[tokio::test]
async fn a_wait_too_short_to_notice_is_not_named() {
    let shared = surface(&Arc::new(Where::default()), None);
    let seen = attending(&shared, "Running /help", async {
        tokio::task::yield_now().await;
        shared.app().activity.clone()
    })
    .await;
    assert_eq!(seen, None);
}

/// A line waiting in `shared`, as it was typed.
fn hold(shared: &Shared, text: &str) {
    shared.app().waiting.push(crate::held::Line {
        draft: crate::input::Draft {
            text: text.to_owned(),
            pasted: Vec::new(),
        },
        alternate: false,
    });
}

/// What the field holds, what still waits, and what Up would bring back, newest last.
fn given_back(shared: &Shared) -> (String, Vec<String>, Vec<String>) {
    let app = shared.app();
    (
        app.input.text().to_owned(),
        app.waiting.texts().map(str::to_owned).collect(),
        app.history.entries().to_vec(),
    )
}

/// What a command or a skill sends waits for the session's place as a prompt does, and
/// what was sent after it must not go ahead of it.
#[tokio::test]
async fn what_waits_behind_a_turn_with_no_place_to_go_comes_back() {
    let failing = || Where::placing(vec![Err(Error::Other("git failed".to_owned()))]);
    let line = "/okf the notes";
    let manager = failing();
    let shared = surface(&manager, None);
    let original = Taking::named("original");
    let mut session: Arc<dyn SessionHandle> = original.clone();
    shared.app().slashed(line);
    hold(&shared, "then this");

    send_command_turns(
        &shared,
        &mut session,
        &caps(&manager),
        &mut Monitor::default(),
        vec!["turn".to_owned()],
        line,
    )
    .await
    .expect("reported on the surface");

    let (field, waiting, history) = given_back(&shared);
    assert_eq!((field.as_str(), waiting.len()), ("then this", 0));
    assert_eq!(history, [line]);
    assert!(original.sent().is_empty());

    let line = "use /okf on it";
    let manager = failing();
    let shared = surface(&manager, None);
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");
    shared.app().slashed_with(line, Vec::new());
    hold(&shared, "then this");

    send_inline_skill_turn(
        &shared,
        &mut session,
        &caps(&manager),
        &mut Monitor::default(),
        InlineSkillTurn {
            turn: "turn".to_owned(),
            line,
            files: Vec::new(),
            steer: false,
        },
    )
    .await
    .expect("reported on the surface");

    let (field, waiting, _) = given_back(&shared);
    assert_eq!(
        (field.as_str(), waiting.len()),
        ("use /okf on it\nthen this", 0),
        "both are words, so both are in the field in their order"
    );
}

/// A `!` line the session would not run, and a line whose skill would not load, are each
/// a line that failed: what was sent after them stays unsent.
#[tokio::test]
async fn what_waits_behind_a_line_that_was_refused_comes_back() {
    let mut session: Arc<dyn SessionHandle> = Taking::named("s");
    let mut attended = attended(&mut session, Signals::none());
    attended.shared.app().placed = true;
    hold(&attended.shared, "then this");
    attended
        .act(Action::Shell("make".to_owned()))
        .await
        .expect("refused on the surface");
    let (field, waiting, _) = given_back(&attended.shared);
    assert_eq!((field.as_str(), waiting.len()), ("then this", 0));

    attended.shared.app().input.take();
    attended
        .shared
        .replace_slash_commands(vec![skill(Unloadable("okf"))]);
    hold(&attended.shared, "and this");
    attended
        .act(Action::InlineSkills {
            line: "use /okf".to_owned(),
            skills: vec!["okf".to_owned()],
            steer: false,
        })
        .await
        .expect("refused on the surface");
    let (field, waiting, _) = given_back(&attended.shared);
    assert_eq!((field.as_str(), waiting.len()), ("and this", 0));
    let said = match attended.shared.app().blocks.last() {
        Some(Block::Note { text, .. }) => text.clone(),
        _ => String::new(),
    };
    assert_eq!(said, unsent("of the error above"));

    // The keys screen is the surface's own, and here it has no keys to read.
    attended.shared.app().input.take();
    attended
        .shared
        .replace_slash_commands(vec![skill(Quiet("keybinds"))]);
    attended
        .shared
        .read_with(crate::terminal::Keyboard::reading(Some(
            futures::stream::empty().boxed(),
        )));
    hold(&attended.shared, "last");
    slash(&attended.shared, attended.session, "/keybinds").await;
    let (field, waiting, _) = given_back(&attended.shared);
    assert_eq!((field.as_str(), waiting.len()), ("last", 0));
}

/// Nothing is released while the person is being asked about leaving, so nothing waits on
/// the stream for it either: every pass of the loop would, and each key behind it.
#[tokio::test(start_paused = true)]
async fn a_surface_asking_about_leaving_does_not_wait_for_how_a_line_ended() {
    let mut session: Arc<dyn SessionHandle> = Taking::named("s");
    let mut attended = attended(&mut session, Signals::none());
    hold(&attended.shared, "one");
    hold(&attended.shared, "two");
    assert!(attended.shared.app().waiting.next(true).is_some());
    attended.shared.app().leaving = Some(Leaving::new(Going::default()));

    let began = tokio::time::Instant::now();
    assert!(!attended.release().await.expect("nothing to send"));

    assert_eq!(began.elapsed(), Duration::ZERO);
}
