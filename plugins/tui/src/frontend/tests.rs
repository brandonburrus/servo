use super::*;
use crate::app::{Block, NoteKind};
use crate::opening::tests::unsent;
use crate::sessions::fake::FakeLibrary;
use async_trait::async_trait;
use crossterm::event::{KeyCode, KeyModifiers};
use futures::future::BoxFuture;
use servo_agent_plugin_sdk::{
    AsideSession, NewSession, StartupAnswer, StartupStep, SwitchTo, WorktreeChoice,
};
use servo_agent_plugin_sdk::{
    CommandActivity, CommittedPayload, Completion, Completions, Event, HistoryPage, Moment,
    SlashCommand, StoredSession, WatchFrom, Watched,
};

use servo_agent_plugin_sdk::{SessionDriver, SessionOps, SessionRef, SessionSurfaces, Sessions};

/// A line that names a skill and a file, as the surface hands it to the session.
fn naming() -> servo_agent_plugin_sdk::Input {
    let names = [4..8, 12..22];
    servo_agent_plugin_sdk::Input::new("use /okf on @notes.txt").with_expand(names.to_vec())
}

/// The words that are marked as names of skills in the line of [`naming`], a list for each
/// time it is shown.
fn rows(shared: &Shared) -> Vec<Vec<String>> {
    let app = shared.app();
    let rows = app.blocks.iter().filter_map(|block| match block {
        Block::User { text, marks, .. } if *text == naming().text => {
            let marks = marks.iter().map(|(mark, _)| text[mark.clone()].to_owned());
            Some(marks.collect())
        }
        _ => None,
    });
    rows.collect()
}

/// A line that names a skill is on screen before its session is known. Where that is another
/// one, it is shown there, and what it names goes with it.
#[tokio::test]
async fn a_line_that_names_a_skill_is_shown_once_wherever_its_session_is_placed() {
    let replacement = Taking::named("replacement");
    let moves = Where::placing(vec![moved(
        Arc::clone(&replacement),
        "working in a new worktree",
        &[],
    )]);
    let stays = Where::placing(vec![Ok(Placed::Kept { note: None })]);
    for (manager, moved) in [(moves, true), (stays, false)] {
        let original = Taking::named("original");
        let shared = surface(&manager, None);
        let mut session: Arc<dyn SessionHandle> = original.clone();
        shared.app().echoed(&naming());

        let next = send_skills(&shared, &mut session, &manager, false).await;

        assert_eq!(next.is_some(), moved, "another session is on screen");
        let (sent, not) = match moved {
            true => (&replacement, &original),
            false => (&original, &replacement),
        };
        assert_eq!(sent.inputs(), [naming()]);
        assert!(!moved || not.inputs().is_empty(), "it is sent once");
        assert_eq!(rows(&shared), [["/okf"]], "moved: {moved}");
    }
}

/// A session that could not be placed is sent nothing, and says why.
#[tokio::test]
async fn a_line_that_names_a_skill_is_not_sent_to_a_session_with_no_place() {
    let manager = Where::placing(vec![Err(Error::Other("git failed".to_owned()))]);
    let shared = surface(&manager, None);
    let original = Taking::named("original");
    let mut session: Arc<dyn SessionHandle> = original.clone();
    shared.app().echoed(&naming());

    let next = send_skills(&shared, &mut session, &manager, false).await;

    assert!(next.is_none());
    assert!(original.inputs().is_empty(), "nothing was sent");
    assert!(says_failed(&shared, "git failed"));
}

/// A line that names a skill steers a turn as any other does, and one that the session keeps
/// for a turn of its own waits in the dock.
#[tokio::test]
async fn a_steered_line_that_names_a_skill_shows_where_it_was_delivered() {
    let turn = TurnId::new("t1");
    let steered = Taking::delivering("original", Delivery::Steered(turn.clone()));
    let manager = Where::placing(vec![Ok(Placed::Kept { note: None })]);
    let shared = surface(&manager, None);
    let mut session: Arc<dyn SessionHandle> = steered.clone();
    send_skills(&shared, &mut session, &manager, true).await;

    assert_eq!(steered.steers(), [naming()]);
    assert!(steered.inputs().is_empty(), "it starts no turn");
    assert_eq!(shared.app().queue.steering(), [naming().text.as_str()]);
    assert!(shared.app().queue.queued().is_empty());

    let queued = Taking::delivering("queued", Delivery::Queued(TurnId::new("t2")));
    let manager = Where::placing(vec![Ok(Placed::Kept { note: None })]);
    let shared = surface(&manager, None);
    let mut session: Arc<dyn SessionHandle> = queued.clone();
    send_skills(&shared, &mut session, &manager, true).await;

    assert_eq!(queued.steers(), [naming()]);
    assert_eq!(
        shared.app().queue.queued(),
        [naming().text.as_str()],
        "it waits in the dock"
    );
    assert!(shared.app().queue.steering().is_empty());
}

/// A line that names a skill comes back as any other steer does when it is refused.
#[tokio::test]
async fn a_line_that_names_a_skill_the_session_will_not_be_steered_by_comes_back() {
    let refusing = Taking::named("original");
    *refusing.refuses.lock().expect("the record is not poisoned") =
        Some(Error::Other("no more room".to_owned()));
    let manager = Where::placing(vec![Ok(Placed::Kept { note: None })]);
    let shared = surface(&manager, None);
    let mut session: Arc<dyn SessionHandle> = refusing;
    shared.app().echoed(&naming());

    send_skills(&shared, &mut session, &manager, true).await;

    assert_eq!(given_back(&shared).0, naming().text);
    let said = match shared.app().blocks.last() {
        Some(Block::Note { text, .. }) => text.clone(),
        _ => String::new(),
    };
    assert_eq!(said, unsent("of the error above"));
}

/// What a prompt names goes where the prompt goes.
#[tokio::test]
async fn a_prompt_that_is_moved_keeps_what_it_names() {
    let replacement = Taking::named("replacement");
    let manager = Where::placing(vec![moved(Arc::clone(&replacement), "moved", &[])]);
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");
    let shared = surface(&manager, None);
    let mut attended = attended_on(Arc::clone(&shared), &manager, &mut session, Signals::none());
    shared.app().input.insert("fix @notes.txt");
    let enter = crossterm::event::KeyEvent::from(KeyCode::Enter);
    let sends = shared.app().key(enter);

    attended.act(sends).await.expect("it is sent");
    ends(&mut attended).await;

    let sent = replacement.inputs();
    let named: Vec<&str> = sent
        .iter()
        .flat_map(|input| {
            let names = input.expand.iter();
            names.map(|name| &input.text[name.clone()])
        })
        .collect();
    assert_eq!(named, ["@notes.txt"]);
}

/// The rows of the open list.
fn offered(shared: &Shared) -> Vec<String> {
    let list = shared.app().list().into_iter();
    list.flat_map(|list| list.rows)
        .map(|row| row.name)
        .collect()
}

/// What a session that has read its workspace offers.
fn files(names: &[&str]) -> Completions {
    let rows = names.iter().map(|name| Completion::new(*name, ""));
    Completions::new(rows.collect())
}

/// A session in this process answers at once, and the frame that shows what was typed has
/// what it offers. The same is not asked about twice.
#[tokio::test]
async fn a_file_that_is_being_named_is_offered_in_the_frame_that_shows_it() {
    let asked = Taking::named("s");
    asked.offers(|_| std::future::ready(Ok(files(&["src/main.rs"]))).boxed());
    let mut session: Arc<dyn SessionHandle> = asked.clone();
    let mut attended = attended(&mut session, Signals::none());
    attended.shared.app().input.insert("fix @mai");

    attended.follow_files();
    assert!(attended.dirty, "there is something to draw");
    assert_eq!(offered(&attended.shared), ["src/main.rs"]);

    attended.dirty = false;
    attended.follow_files();
    assert!(!attended.dirty, "nothing is new");
    assert_eq!(asked.completed(), ["mai"]);
}

/// A session that cannot say what finishes a name has no file to offer, and the list does not
/// wait for one.
#[tokio::test]
async fn a_session_that_refuses_to_complete_offers_no_file() {
    let asked = Taking::named("s");
    asked.offers(|_| std::future::ready(Err(Error::Other("no".to_owned()))).boxed());
    let mut session: Arc<dyn SessionHandle> = asked;
    let mut attended = attended(&mut session, Signals::none());
    attended.shared.app().input.insert("fix @mai");

    attended.follow_files();

    assert!(offered(&attended.shared).is_empty());
    assert!(!attended.shared.app().files.reading());
    assert!(!attended.shown.files.is_waiting());
}

/// A workspace that is still being read is asked about again, a tick later, until it has all
/// been read.
#[tokio::test]
async fn a_workspace_that_is_still_read_is_asked_about_again() {
    let asked = Taking::named("s");
    let reading = std::sync::atomic::AtomicBool::new(true);
    asked.offers(move |_| {
        let first = reading.swap(false, std::sync::atomic::Ordering::SeqCst);
        let files = match first {
            true => files(&[]).with_reading(true),
            false => files(&["src/main.rs"]),
        };
        std::future::ready(Ok(files)).boxed()
    });
    let mut session: Arc<dyn SessionHandle> = asked.clone();
    let mut attended = attended(&mut session, Signals::none());
    attended.shared.app().input.insert("fix @mai");

    attended.follow_files();
    assert!(attended.shared.app().files.reading());
    for _ in 0..3 {
        attended.tick();
        attended.follow_files();
    }

    assert_eq!(offered(&attended.shared), ["src/main.rs"]);
    assert_eq!(asked.completed(), ["mai", "mai"]);
}

/// What the session that was left had to offer is no answer of the one that is shown now.
#[tokio::test]
async fn another_session_is_asked_anew_for_the_file_that_is_being_named() {
    let left = Taking::named("left");
    left.offers(|_| std::future::pending().boxed());
    let next = Taking::created_in("next", "/elsewhere");
    next.offers(|_| std::future::ready(Ok(files(&["b/main.rs"]))).boxed());
    let mut session: Arc<dyn SessionHandle> = left;
    let mut attended = attended(&mut session, Signals::none());
    attended.shared.app().input.insert("fix @mai");
    attended.follow_files();
    assert!(attended.shown.files.is_waiting());

    attended.open(next.clone(), None, None);
    ends(&mut attended).await;
    attended.shared.app().input.take();
    attended.shared.app().input.insert("fix @mai");
    attended.follow_files();

    assert_eq!(next.completed(), ["mai"]);
    assert_eq!(offered(&attended.shared), ["b/main.rs"]);
}

pub(crate) fn entry<T: SlashCommand + 'static>(command: T) -> Arc<SlashCommandEntry> {
    Arc::new(SlashCommandEntry::ordinary(Arc::new(command)))
}

pub(super) struct Dropped(pub(super) Arc<std::sync::atomic::AtomicBool>);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

use servo_agent_plugin_sdk::{
    ChildSpec, Delivery, FrontendServices, ListFilter, Listing, ModelInfo, Placed, ResumeTarget,
    Spawned,
};
use servo_agent_plugin_sdk::{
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

    async fn send(&self, _input: servo_agent_plugin_sdk::Input) -> Result<TurnId> {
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
        event: Box::new(servo_agent_plugin_sdk::Event::committed(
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
        reason: servo_agent_plugin_sdk::ModelChangeReason::Owner,
        from: None,
        error_kind: None,
    })));
    // A reload can move the model's default level without any override.
    assert!(touches_reasoning(&event(
        CommittedPayload::SessionReloaded {
            system_prompt_layout: None,
            system_prompt_sha256: servo_agent_plugin_sdk::Sha256Hex::new("abc"),
            system_prompt_blob: servo_agent_plugin_sdk::BlobRef::new("sha256:abc"),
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
        event: Box::new(servo_agent_plugin_sdk::Event::committed(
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
    let failed = servo_agent_plugin_sdk::Error::Other("the log is not writable".to_owned());
    let palette = servo_agent_plugin_sdk::palette::Palette::none();
    assert_eq!(
        finish(
            &id,
            true,
            TurnReason::Completed,
            Some(&failed),
            &palette,
            None
        ),
        1
    );
    assert_eq!(
        finish(&id, true, TurnReason::Completed, None, &palette, None),
        0,
        "a session that closed cleanly exits clean"
    );
    assert_eq!(
        finish(
            &id,
            true,
            TurnReason::Interrupted,
            Some(&failed),
            &palette,
            None
        ),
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
        event: Box::new(servo_agent_plugin_sdk::Event::committed(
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
        servo_agent_plugin_sdk::Presentation::default()
            .with_commands(servo_agent_plugin_sdk::CommandLevel::Output)
            .with_transcript(servo_agent_plugin_sdk::TranscriptVerbosity::Full)
            .with_submit_while_running(servo_agent_plugin_sdk::SubmitWhileRunning::Queue)
            .with_editing_mode(servo_agent_plugin_sdk::EditingMode::Vim)
            .with_notifications(
                servo_agent_plugin_sdk::Notifications::default()
                    .with_method(servo_agent_plugin_sdk::NotifyMethod::Off),
            ),
    );
    let info = Finished::on("a/model").info.expect("the session has info");
    let mut app = App::new(String::new(), History::at(None));
    app.commands = servo_agent_plugin_sdk::CommandLevel::Description;
    app.transcript = servo_agent_plugin_sdk::TranscriptVerbosity::Condensed;
    apply_presentation(&mut app, Some(&manager), Path::new(&info.cwd));
    assert_eq!(app.commands, servo_agent_plugin_sdk::CommandLevel::Output);
    assert_eq!(
        app.transcript,
        servo_agent_plugin_sdk::TranscriptVerbosity::Full
    );
    assert_eq!(
        app.submit_while_running,
        servo_agent_plugin_sdk::SubmitWhileRunning::Queue,
        "what Enter does is the destination workspace's too"
    );
    assert!(app.hands.is_some(), "and so is how the line is edited");
    assert_eq!(
        app.notifications.method,
        servo_agent_plugin_sdk::NotifyMethod::Off,
        "and so is what the person is told"
    );
}

/// A manager that only writes down what it was asked to open, so the request a
/// surface makes can be read back without a store behind it.
#[derive(Default)]
pub(super) struct Where {
    /// Held by a create until the test lets it go, when there is one.
    gate: Option<Arc<tokio::sync::Notify>>,
    created: std::sync::Mutex<Vec<CreateOpts>>,
    resumed: std::sync::Mutex<Vec<ResumeOpts>>,
    presentation: std::sync::Mutex<Option<servo_agent_plugin_sdk::Presentation>>,
    /// What being asked where a session belongs answers, oldest first. Asked
    /// past the end, it keeps the session where it is.
    placements: std::sync::Mutex<std::collections::VecDeque<Result<Placed>>>,
    /// How many times it was asked where a session belongs.
    asked: std::sync::Mutex<usize>,
    closed: std::sync::Mutex<Vec<SessionId>>,
    /// What it was told of each session a surface left, which it does not end.
    left: std::sync::Mutex<Vec<EndReason>>,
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
    pub(super) fn placing(answers: Vec<Result<Placed>>) -> Arc<Self> {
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

    pub(super) fn closed(&self) -> Vec<SessionId> {
        self.closed
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    pub(super) fn left(&self) -> Vec<EndReason> {
        self.left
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

    async fn close(&self, session: Arc<dyn SessionHandle>, _reason: EndReason) -> Result<()> {
        self.closed
            .lock()
            .expect("the record is not poisoned")
            .push(session.id());
        Ok(())
    }

    async fn leave(&self, _session: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()> {
        self.left
            .lock()
            .expect("the record is not poisoned")
            .push(reason);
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
impl servo_agent_plugin_sdk::SessionControl for Where {
    async fn startup(&self) -> Result<StartupStep> {
        self.startup
            .lock()
            .expect("the record is not poisoned")
            .take()
            .unwrap_or_else(|| Ok(StartupStep::ready(StartupAnswer::proceed())))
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
    fn presentation(&self, _cwd: &Path) -> servo_agent_plugin_sdk::Presentation {
        self.presentation
            .lock()
            .expect("the record is not poisoned")
            .clone()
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
pub(super) fn caps(manager: &Arc<Where>) -> Capabilities {
    Capabilities {
        sessions: Arc::clone(manager) as Arc<dyn Sessions>,
        control: Some(Arc::clone(manager) as Arc<dyn servo_agent_plugin_sdk::SessionControl>),
        surfaces: Some(Arc::clone(manager) as Arc<dyn SessionSurfaces>),
        providers: None,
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

    let mut monitor = Monitor::default();
    let turn = || vec!["the skill".to_owned()];
    let caps = caps(&manager);
    let moved = send_command_turns(&shared, &mut session, &caps, &mut monitor, turn(), "/okf");
    assert!(moved.await.expect("it is sent").is_some(), "it moved");
    assert_eq!(session.id(), replacement.id(), "the replacement is shown");
    assert!(shared.app().placed);

    // The manager has one answer to give, and would fail a second question.
    let again = send_command_turns(&shared, &mut session, &caps, &mut monitor, turn(), "/okf");
    assert!(again.await.expect("it is sent").is_none(), "it stays");
    assert_eq!(replacement.sent(), ["the skill", "the skill"]);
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
    assert!(
        shared.app().queue.queued().is_empty(),
        "nothing waits to be sent"
    );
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
        servo_agent_plugin_sdk::palette::Theme::builtin("light-high-contrast").expect("a built-in"),
    );
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");
    let _stream = switch(
        &shared,
        &mut session,
        Taking::named("next"),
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
    let started = matches!(sent.came, Came::Sent { taken: Ok(_), .. });
    assert!(started, "the turn started");
    assert!(!monitor.calls.busy(&session));
}

/// A turn the session gives up on after taking the prompt is still reported.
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

    attended
        .act(Action::Send("fix it".to_owned()))
        .await
        .expect("nothing is refused yet");
    ends(&mut attended).await;
    assert!(!says_failed(&shared, "the log is full"));
    fail.send(()).expect("the send is still held");
    let sent = within(attended.monitor.calls.next()).await;
    attended.land(sent.expect("the failure is heard"));

    assert!(says_failed(&shared, "the log is full"));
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

    assert_eq!(shared.app().queue.queued(), ["fix it"]);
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

    let effort = servo_agent_plugin_sdk::ReasoningEffort::parse("high").expect("a level");
    let tuned = FrontendStart::default()
        .with_effort(Some(effort.clone()))
        .with_worktree(servo_agent_plugin_sdk::WorktreeChoice::New(None));
    open(&manager, &tuned, Path::new("/work"))
        .await
        .expect("a session in a worktree opens");
    let created = manager.created();
    assert_eq!(
        created[1].worktree,
        servo_agent_plugin_sdk::WorktreeChoice::New(None)
    );
    assert_eq!(created[1].open.effort, Some(effort.clone()));
    assert!(created[1].open.asks, "a person is there to answer");

    let unset = FrontendStart::default()
        .with_resume(Some(ResumeTarget::Latest))
        .with_effort(Some(effort.clone()));
    open(&manager, &unset, Path::new("/work"))
        .await
        .expect("the newest session resumes");
    assert_eq!(
        manager.resumed()[1].model,
        None,
        "a resume that named no model keeps the one it was stored with"
    );
    assert_eq!(manager.resumed()[1].open.effort, Some(effort));
}

/// What finishes a name.
type Completes = Box<dyn Fn(&str) -> BoxFuture<'static, Result<Completions>> + Send>;

/// A session that keeps the prompts it is sent and has no log behind it, as a
/// session that has not run a turn has none: its snapshot says nothing about
/// it, and only the handle can name the directory it works in.
pub(super) struct Taking {
    id: &'static str,
    /// What the next send is answered with, once it is; at once and well without one.
    answer: std::sync::Mutex<Option<BoxFuture<'static, Result<TurnId>>>>,
    dir: Option<PathBuf>,
    sent: std::sync::Mutex<Vec<servo_agent_plugin_sdk::Input>>,
    steered: std::sync::Mutex<Vec<servo_agent_plugin_sdk::Input>>,
    /// How it answers a name to complete, and those it was asked about.
    offers: std::sync::Mutex<Option<Completes>>,
    completed: std::sync::Mutex<Vec<String>>,
    delivery: std::sync::Mutex<Option<Delivery>>,
    /// Why no steer is taken, when none is.
    refuses: std::sync::Mutex<Option<Error>>,
    /// What a subscription replays before it goes quiet.
    log: Vec<servo_agent_plugin_sdk::Event>,
    /// How often the whole history was asked for.
    snapshots: std::sync::atomic::AtomicUsize,
    /// What it was told of whether the person has it in view.
    pub(super) in_view: std::sync::Mutex<Vec<bool>>,
}

impl Taking {
    pub(super) fn named(id: &'static str) -> Arc<Self> {
        Self::working_in(id, None)
    }

    pub(super) fn working_in(id: &'static str, dir: Option<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            id,
            answer: std::sync::Mutex::new(None),
            dir,
            sent: std::sync::Mutex::new(Vec::new()),
            steered: std::sync::Mutex::new(Vec::new()),
            offers: std::sync::Mutex::new(None),
            completed: std::sync::Mutex::new(Vec::new()),
            delivery: std::sync::Mutex::new(None),
            refuses: std::sync::Mutex::new(None),
            log: Vec::new(),
            snapshots: std::sync::atomic::AtomicUsize::new(0),
            in_view: std::sync::Mutex::default(),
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
        let created = servo_agent_plugin_sdk::Event::committed(
            1,
            "1970-01-01T00:00:00.000Z",
            servo_agent_plugin_sdk::CommittedPayload::SessionCreated {
                system_prompt_layout: None,
                schema_version: servo_agent_plugin_sdk::EVENT_SCHEMA_VERSION,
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
                system_prompt_blob: servo_agent_plugin_sdk::BlobRef::new(""),
                reasoning_effort: None,
                forked_from: None,
                automation: None,
                purpose: None,
                handed_off_from: None,
                source: None,
                chat: false,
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

    /// The words of what was sent.
    pub(super) fn sent(&self) -> Vec<String> {
        self.inputs().into_iter().map(|input| input.text).collect()
    }

    fn inputs(&self) -> Vec<servo_agent_plugin_sdk::Input> {
        self.sent
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    fn steers(&self) -> Vec<servo_agent_plugin_sdk::Input> {
        self.steered
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    /// Have it answer each name to complete with `offers`.
    fn offers(
        &self,
        offers: impl Fn(&str) -> BoxFuture<'static, Result<Completions>> + Send + 'static,
    ) {
        *self.offers.lock().expect("the record is not poisoned") = Some(Box::new(offers));
    }

    /// The names it was asked to complete.
    fn completed(&self) -> Vec<String> {
        self.completed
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

    async fn complete(&self, typed: &str) -> Result<Completions> {
        self.completed
            .lock()
            .expect("the record is not poisoned")
            .push(typed.to_owned());
        let answer = {
            let offers = self.offers.lock().expect("the record is not poisoned");
            offers.as_ref().map(|offers| offers(typed))
        };
        match answer {
            Some(answer) => answer.await,
            None => Ok(Completions::default()),
        }
    }
}

#[async_trait]
impl SessionDriver for Taking {
    fn set_in_view(&self, in_view: bool) {
        self.in_view
            .lock()
            .expect("the record is not poisoned")
            .push(in_view);
    }

    async fn ask(&self, _task: &str) -> Result<String> {
        Err(Error::Other("this session takes no tasks".into()))
    }

    async fn send(&self, input: servo_agent_plugin_sdk::Input) -> Result<TurnId> {
        self.sent
            .lock()
            .expect("the record is not poisoned")
            .push(input);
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

    async fn steer(&self, input: servo_agent_plugin_sdk::Input) -> Result<Delivery> {
        let refusal = self.refuses.lock().expect("the record is not poisoned");
        if let Some(error) = &*refusal {
            return Err(error.clone());
        }
        self.steered
            .lock()
            .expect("the record is not poisoned")
            .push(input);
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

    async fn watch(&self, _from: WatchFrom) -> Result<Watched> {
        let page = HistoryPage::new(self.log.clone(), false);
        let position = self.log.last().and_then(Event::seq).unwrap_or(0);
        let nothing = Box::pin(futures::stream::pending());
        Ok(Watched::new(Moment::new(page, position), nothing))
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
pub(super) fn checkout(name: &str, branch: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "servo-agent-tui-frontend-{name}-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(dir.join(".git")).expect("mkdir");
    std::fs::write(dir.join(".git/HEAD"), format!("ref: refs/heads/{branch}\n")).expect("write");
    dir
}

/// A surface on `manager` with nothing drawn yet, titled on `dir` when given.
pub(super) fn surface(manager: &Arc<Where>, dir: Option<&Path>) -> Arc<Shared> {
    let mut app = App::new("a/model".to_owned(), History::at(None));
    if let Some(dir) = dir {
        app.opened(&dir.display().to_string());
    }
    let sessions = Arc::clone(manager) as Arc<dyn servo_agent_plugin_sdk::Sessions>;
    let host = servo_agent_plugin_sdk::FrontendHost::new(sessions)
        .with_control(Arc::clone(manager) as Arc<dyn servo_agent_plugin_sdk::SessionControl>)
        .with_surfaces(Arc::clone(manager) as Arc<dyn servo_agent_plugin_sdk::SessionSurfaces>);
    Arc::new(Shared::detached_with(app, host))
}

/// Have the surface do `act`, and go on until nothing is at work beside the loop. Answers
/// with the stream of the session on screen when that is another one now.
async fn driven(
    shared: &Arc<Shared>,
    session: &mut Arc<dyn SessionHandle>,
    caps: &Capabilities,
    monitor: &mut Monitor,
    act: impl FnOnce(&mut Attended<'_>),
) -> Result<Option<EventStream>> {
    let before = Arc::clone(session);
    let manager = Arc::new(Where::default());
    let mut attended = attended_on(Arc::clone(shared), &manager, session, Signals::none());
    attended.caps = caps.clone();
    attended.monitor = std::mem::take(monitor);
    act(&mut attended);
    let ended = loop {
        if let Err(error) = attended.finish() {
            break Err(error);
        }
        if attended.running.is_none() {
            break Ok(());
        }
        let landed = within(attended.monitor.calls.next()).await;
        attended.land(landed.expect("the work is out"));
    };
    *monitor = std::mem::take(&mut attended.monitor);
    let stream = attended.shown.stream;
    ended.map(|()| (!Arc::ptr_eq(&before, attended.session)).then_some(stream))
}

/// Send a typed prompt, as the loop does.
async fn deliver(
    shared: &Arc<Shared>,
    session: &mut Arc<dyn SessionHandle>,
    caps: &Capabilities,
    monitor: &mut Monitor,
    line: String,
) -> Result<Option<EventStream>> {
    let input = shared.app().wire(&line).0;
    driven(shared, session, caps, monitor, |attended| {
        attended.send_placed(Outgoing::Prompt(input));
    })
    .await
}

/// Send the turns that a command asked to, as the loop does.
async fn send_command_turns(
    shared: &Arc<Shared>,
    session: &mut Arc<dyn SessionHandle>,
    caps: &Capabilities,
    monitor: &mut Monitor,
    turns: Vec<String>,
    line: &str,
) -> Result<Option<EventStream>> {
    let line = line.to_owned();
    shared.app().waiting.sends_a_turn();
    driven(shared, session, caps, monitor, |attended| {
        attended.send_placed(Outgoing::Turns { turns, line });
    })
    .await
}

/// Send the line of [`naming`], as the loop does.
async fn send_skills(
    shared: &Arc<Shared>,
    session: &mut Arc<dyn SessionHandle>,
    manager: &Arc<Where>,
    steer: bool,
) -> Option<EventStream> {
    let input = naming();
    let mut monitor = Monitor::default();
    driven(shared, session, &caps(manager), &mut monitor, |attended| {
        attended.send_placed(Outgoing::Skills { input, steer });
    })
    .await
    .expect("what fails is said on the surface")
}

/// Put `next` up, as the loop does for a command that opened it.
pub(super) async fn switch(
    shared: &Arc<Shared>,
    session: &mut Arc<dyn SessionHandle>,
    next: Arc<dyn SessionHandle>,
    caps: &Capabilities,
    monitor: &mut Monitor,
) -> Result<EventStream> {
    let moved = driven(shared, session, caps, monitor, |attended| {
        attended.open(next, None, None);
    });
    Ok(moved.await?.expect("another session is on screen"))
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

/// A `!` line may switch the branch, and so may any other program while nothing runs.
#[test]
fn the_branch_is_read_after_a_shell_line_and_once_a_second_at_rest() {
    let old = || Instant::now().checked_sub(BRANCH).expect("a second ago");
    let mut read = BranchRead::default();
    assert!(!read.is_due(false, false), "it was just read");
    read.at = old();
    assert!(!read.is_due(true, true), "the line still runs");
    assert!(read.is_due(false, true), "the line ended");
    assert!(!read.is_due(false, false));
    read.at = old();
    assert!(!read.is_due(false, true), "a turn runs");
    assert!(read.is_due(false, false));
    assert!(!read.is_due(false, false));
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
        servo_agent_plugin_sdk::Presentation::default()
            .with_commands(servo_agent_plugin_sdk::CommandLevel::Output)
            .with_transcript(servo_agent_plugin_sdk::TranscriptVerbosity::Full)
            .with_submit_while_running(servo_agent_plugin_sdk::SubmitWhileRunning::default()),
    );
    let shared = surface(&manager, Some(&main));
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");
    let fresh = Taking::working_in("fresh", Some(worktree.clone()));

    let _stream = switch(
        &shared,
        &mut session,
        fresh,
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
        servo_agent_plugin_sdk::TranscriptVerbosity::Full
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

    fn slot(&self) -> servo_agent_plugin_sdk::PromptAdornmentSlot {
        servo_agent_plugin_sdk::PromptAdornmentSlot::AboveLeft
    }

    fn render(
        &self,
        _: &servo_agent_plugin_sdk::PromptAdornmentEnv<'_>,
    ) -> Option<Vec<servo_agent_plugin_sdk::PromptAdornmentSpan>> {
        self.renders
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Some(vec![servo_agent_plugin_sdk::PromptAdornmentSpan::new(
            "counting",
            servo_agent_plugin_sdk::palette::Role::Accent,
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

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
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
    let manager = Where::starting(Ok(StartupStep::ready(StartupAnswer::stop())));

    assert_eq!(run_on(&manager).await, Ok(0));
    assert!(manager.created().is_empty(), "no session was opened");
}

/// A session that opened and cannot be shown is given back, and not ended: it may be at work
/// for somebody else.
#[tokio::test]
async fn a_session_whose_log_cannot_be_read_is_given_back() {
    let manager = Arc::new(Where::default());

    assert!(run_on(&manager).await.is_err());
    assert_eq!(manager.created().len(), 1);
    assert_eq!(manager.left(), [EndReason::Error]);
    assert!(manager.closed().is_empty());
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

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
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
pub(super) async fn within<T>(what: impl Future<Output = T>) -> T {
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
) -> (Arc<Shared>, Arc<dyn SessionHandle>) {
    let shared = surface(&Arc::new(Where::default()), None);
    shared.replace_slash_commands(vec![Arc::new(SlashCommandEntry::ordinary(Floats::with(
        reply,
    )))]);
    (shared, Taking::named("s"))
}

/// A command that floats a box is over at once, with the box up and pending: one that
/// waited for its reply would hold every line sent meanwhile.
#[tokio::test]
async fn a_command_that_floats_a_box_returns_to_the_loop_at_once() {
    let (shared, mut session) = floating(Box::pin(std::future::pending()));

    within(slash(&shared, &mut session, "/float what is a mutex")).await;

    let app = shared.app();
    assert_eq!(
        app.aside.as_ref().map(|open| open.question.as_str()),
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
    let (shared, mut session) = floating(Box::pin(std::future::pending()));
    let mut reply = Reply::default();
    assert!(
        !reply.is_waiting(),
        "nothing is out before a command floats one"
    );

    slash(&shared, &mut session, "/float").await;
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
    let (shared, mut session) = floating(reply);
    let mut waiting = Reply::default();
    slash(&shared, &mut session, "/float").await;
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
    let (shared, mut session) = floating(reply);
    let mut waiting = Reply::default();
    slash(&shared, &mut session, "/float").await;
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
    let (shared, mut session) = floating(reply);
    let mut waiting = Reply::default();
    slash(&shared, &mut session, "/float").await;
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
    let (shared, mut session) = floating(Box::pin(async move {
        let _held = held;
        std::future::pending().await
    }));
    let mut waiting = Reply::default();
    slash(&shared, &mut session, "/float").await;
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

/// A side question that is closed keeps its reply, holds up nothing that is sent after it,
/// and is there when `/btw` opens it again. `Ctrl+C` is what drops the reply.
#[tokio::test]
async fn a_closed_side_question_keeps_its_reply_until_it_is_stopped() {
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let held = Dropped(Arc::clone(&dropped));
    let (shared, _session) = floating(Box::pin(std::future::pending()));
    shared.app().asking = Some("/btw why".to_owned());
    let reply = async move {
        let _held = held;
        std::future::pending().await
    };
    shared.aside("why", Box::pin(reply)).await.expect("floated");
    let mut waiting = Reply::default();
    waiting.follow(&shared);
    assert!(shared.app().aside_holds(), "the lines sent after it wait");

    let key = |code, modifiers| shared.app().key(KeyEvent::new(code, modifiers));
    key(KeyCode::Esc, KeyModifiers::NONE);
    waiting.follow(&shared);
    assert!(waiting.is_waiting(), "it goes on");
    assert!(!shared.app().aside_holds(), "and nothing waits for it");

    assert!(shared.app().reopen());
    assert!(!shared.app().aside_holds(), "nor once it is open again");
    key(KeyCode::Char('c'), KeyModifiers::CONTROL);
    waiting.follow(&shared);
    assert!(dropped.load(std::sync::atomic::Ordering::SeqCst));
    assert!(!waiting.is_waiting());
}

/// A second box replaces the first, and the first one's reply is dropped as the
/// loop takes the second's.
#[tokio::test]
async fn a_second_box_takes_over_from_the_first_reply() {
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let held = Dropped(Arc::clone(&dropped));
    let (shared, mut session) = floating(Box::pin(async move {
        let _held = held;
        std::future::pending().await
    }));
    let mut waiting = Reply::default();
    slash(&shared, &mut session, "/float").await;
    waiting.follow(&shared);

    shared.replace_slash_commands(vec![Arc::new(SlashCommandEntry::ordinary(Floats::with(
        Box::pin(std::future::pending()),
    )))]);
    slash(&shared, &mut session, "/float").await;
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
    let (shared, mut session) = floating(Box::pin(async move {
        let _held = held;
        std::future::pending().await
    }));
    let mut waiting = Reply::default();
    slash(&shared, &mut session, "/float").await;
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

/// The session on screen stays, and the other one works where nobody looks.
#[tokio::test]
async fn a_session_beside_this_one_starts_in_the_background() {
    let manager = Arc::new(Where::default());
    let new = NewSession::default().with_cwd("/work");
    let aside = || SwitchTo::Aside(AsideSession::new(new.clone(), "fix it"));
    let refused = surface(&manager, None).switch_to(aside()).await;
    let refused = refused.expect_err("nothing keeps such sessions");
    assert!(refused.to_string().contains("in the background"));

    let library = FakeLibrary::of([], []);
    let sessions = Arc::clone(&manager) as Arc<dyn servo_agent_plugin_sdk::Sessions>;
    let host = servo_agent_plugin_sdk::FrontendHost::new(sessions)
        .with_library(Arc::clone(&library) as Arc<dyn servo_agent_plugin_sdk::SessionLibrary>);
    let app = App::new("a/model".to_owned(), History::at(None));
    let shared = Arc::new(Shared::detached_with(app, host));
    let started = shared.switch_to(aside()).await.expect("it starts");
    assert_eq!(library.did(), ["started in /work: fix it"]);
    assert_eq!(started.id.as_str(), "fresh-0");
    assert!(shared.take_switch().is_none());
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

/// It may have been at work before the command opened it, and nobody asked to end it.
#[tokio::test]
async fn a_session_nobody_will_see_goes_on_where_it_can() {
    let manager = Arc::new(Where::default());
    let session = crate::agents::fake::FakeTree::of([]);
    session.in_its_own_process(2, false);
    surface(&manager, None).discard(session).await;

    let left = manager.left.lock().expect("the record is not poisoned");
    assert_eq!(*left, [EndReason::Completed]);
    let closed = manager.closed.lock().expect("the record is not poisoned");
    assert!(closed.is_empty(), "{closed:?}");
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

use crate::agents::fake::{FakeTree, agent};
use servo_agent_plugin_sdk::{AgentInfo, AgentState};
use std::sync::atomic::Ordering;

/// The loop's state over `session`, with nothing to read keys from.
pub(super) fn attended(session: &mut Arc<dyn SessionHandle>, signals: Signals) -> Attended<'_> {
    let manager = Arc::new(Where::default());
    let shared = surface(&manager, None);
    attended_on(shared, &manager, session, signals)
}

/// The same on a surface that is there already, over `manager`.
pub(super) fn attended_on<'a>(
    shared: Arc<Shared>,
    manager: &Arc<Where>,
    session: &'a mut Arc<dyn SessionHandle>,
    signals: Signals,
) -> Attended<'a> {
    Attended {
        shared,
        session,
        caps: caps(manager),
        signals: Arc::new(signals),
        shown: OnScreen::saying(Box::pin(futures::stream::pending())),
        reaching: Reaching::default(),
        said_of_it: None,
        gives_up: false,
        fell: None,
        chosen: None,
        monitor: Monitor::default(),
        running: None,
        moving_on: Default::default(),
        jobs: Default::default(),
        reply: Reply::default(),
        agents: crate::agents::Watch::default(),
        cost: crate::cost::Watch::default(),
        usage: crate::usage::Watch::default(),
        diff: crate::diff::Watch::default(),
        upkeep: Default::default(),
        choosing: crate::sessions::Watch::default(),
        reading: super::Reading::default(),
        resolving: None,
        elsewhere: Elsewhere::default(),
        contributed: Contributed::default(),
        branch: BranchRead::default(),
        leaving: None,
        parting: None,
        listening: Listening::default(),
        telling: Telling::default(),
        dirty: false,
        arrived: false,
        resized: false,
    }
}

/// Leave as the loop does, for `failure` or for what the app says.
pub(super) async fn leaves(attended: Attended<'_>, failure: Option<Error>) -> Result<u8> {
    let why = match failure {
        Some(error) => Why::Failed(error),
        None => match attended.quits() {
            Some(why) => why,
            None if attended.shown.over => Why::Over,
            None => Why::Gone,
        },
    };
    attended.leave(why).await
}

/// Do what a command came to, as the loop does once it has ended.
pub(super) async fn ends(attended: &mut Attended<'_>) {
    loop {
        attended.finish().expect("the loop carries on");
        if attended.running.is_none() {
            return;
        }
        let landed = within(attended.monitor.calls.next()).await;
        attended.land(landed.expect("the command is out"));
    }
}

/// Run `line` on `shared` to its end.
pub(super) async fn slash(shared: &Arc<Shared>, session: &mut Arc<dyn SessionHandle>, line: &str) {
    let manager = Arc::new(Where::default());
    let mut attended = attended_on(Arc::clone(shared), &manager, session, Signals::none());
    attended.run_slash(line.to_owned());
    ends(&mut attended).await;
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

/// A session in a process of its own is ended without a question when nothing is in it, left
/// when another terminal shows it, and otherwise the person says what becomes of it.
#[tokio::test(start_paused = true)]
async fn a_session_that_can_go_on_is_ended_left_or_asked_about() {
    use Parting::{Ends, ShownElsewhere};
    let turn = Some("Still running: 1 turn");
    let job = Some("Still running: 1 job");
    let more = Some("This session is not done yet");
    for (surfaces, empty, busy, jobs, said, parting) in [
        (1, true, false, 0, None, Ends),
        (1, false, true, 0, turn, Ends),
        (1, false, false, 1, job, Ends),
        // It is told of a moment later than what is counted.
        (1, true, false, 1, job, Ends),
        (1, false, false, 0, more, Ends),
        (2, true, false, 0, None, ShownElsewhere),
        (2, false, true, 1, None, ShownElsewhere),
    ] {
        let tree = FakeTree::of([]);
        tree.in_its_own_process(surfaces, empty);
        tree.turn.send_replace(busy);
        tree.jobs.store(jobs, Ordering::SeqCst);
        let mut session: Arc<dyn SessionHandle> = tree.clone();
        let mut attended = attended(&mut session, Signals::none());
        attended.act(Action::Quit).await.expect("taken");
        decided(&mut attended).await;
        // One that is left is so once what was sent to it has arrived.
        attended.answer_leaving();
        let case = format!("{surfaces} surfaces, empty: {empty}, turn: {busy}, {jobs} jobs");
        assert_eq!(asked_about(&attended).as_deref(), said, "{case}");
        let app = attended.shared.app();
        assert_eq!(app.parting, parting, "{case}");
        if let Some(leaving) = &app.leaving {
            assert_eq!(leaving.question.choices.len(), 3, "{case}");
        }
    }
}

/// While the question stands, another terminal can join, and the session can come to rest or
/// end.
#[tokio::test(start_paused = true)]
async fn what_becomes_of_a_session_under_the_question_answers_it() {
    for (happens, parting) in [
        (0, Parting::Ends),
        (1, Parting::ShownElsewhere),
        (2, Parting::Ends),
    ] {
        let tree = FakeTree::of(working(1));
        tree.in_its_own_process(1, false);
        let mut session: Arc<dyn SessionHandle> = tree.clone();
        let mut attended = attended(&mut session, Signals::none());
        attended.shared.quit();
        decided(&mut attended).await;
        assert!(asked_about(&attended).is_some());
        match happens {
            0 => {
                tree.get("1").end(AgentState::Finished);
                attended.tick();
                assert_eq!(
                    asked_about(&attended).as_deref(),
                    Some("This session is not done yet"),
                    "the model has not read what the agent answered"
                );
                tree.in_its_own_process(1, true);
            }
            1 => tree.in_its_own_process(2, false),
            _ => {
                tree.get("1").end(AgentState::Finished);
                tree.ended.store(true, Ordering::SeqCst);
            }
        }
        attended.tick();
        attended.answer_leaving();
        assert_eq!(asked_about(&attended), None);
        assert_eq!(attended.shared.app().parting, parting);
    }
}

/// `/detach` asks nothing, whatever goes on. A session of this process says why it cannot be
/// left running.
#[tokio::test(start_paused = true)]
async fn detaching_leaves_at_once_where_the_session_can_go_on() {
    for (hosted, by_key) in [(true, true), (true, false), (false, false)] {
        let tree = FakeTree::of(working(1));
        tree.turn.send_replace(true);
        if hosted {
            tree.in_its_own_process(1, false);
        }
        let mut session: Arc<dyn SessionHandle> = tree;
        let mut attended = attended(&mut session, Signals::none());
        attended.shared.replace_slash_commands(Vec::new());
        match by_key {
            true => attended.act(Action::Detach).await.expect("taken"),
            false => attended.run_slash("/detach".to_owned()),
        }
        attended.answer_leaving();
        let app = attended.shared.app();
        assert_eq!(app.quit, hosted);
        assert!(app.leaving.is_none());
        let said: Vec<_> = app
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Failure { problem, hint, .. } => Some((&**problem, &**hint)),
                _ => None,
            })
            .collect();
        if hosted {
            assert_eq!(app.parting, Parting::Detached);
            assert!(said.is_empty(), "{said:?}");
        } else {
            let why =
                "this session cannot be left running: it runs in this terminal and ends with it";
            let hint = "/quit ends and saves it, and servo session resume opens it again";
            assert_eq!(said, [(why, hint)]);
        }
    }
}

/// What the process exits with, and what is done with the session: a person ends it or
/// leaves it, and a terminal that is lost leaves the host to decide.
#[tokio::test(start_paused = true)]
async fn a_session_that_goes_on_is_left_and_the_exit_code_says_how_it_went() {
    let lost = || Error::Other("the terminal is gone".to_owned());
    let quits = (Signals::none as fn() -> Signals, true);
    let signalled = (Signals::raised as fn() -> Signals, true);
    let keys_gone = (Signals::none as fn() -> Signals, false);
    for ((signals, quit), parting, failure, ends, code, left) in [
        (
            quits,
            Parting::Detached,
            None,
            false,
            0,
            Some(EndReason::Completed),
        ),
        (
            quits,
            Parting::ShownElsewhere,
            None,
            false,
            0,
            Some(EndReason::Completed),
        ),
        // The signal came while what they sent was still on its way.
        (
            signalled,
            Parting::Detached,
            None,
            false,
            0,
            Some(EndReason::Completed),
        ),
        (quits, Parting::Ends, None, true, 3, None),
        (
            signalled,
            Parting::Ends,
            None,
            false,
            0,
            Some(EndReason::Interrupted),
        ),
        (
            signalled,
            Parting::Ends,
            None,
            true,
            3,
            Some(EndReason::Interrupted),
        ),
        (
            keys_gone,
            Parting::Ends,
            None,
            false,
            0,
            Some(EndReason::Interrupted),
        ),
        (
            keys_gone,
            Parting::Ends,
            None,
            true,
            3,
            Some(EndReason::Interrupted),
        ),
        (
            keys_gone,
            Parting::Ends,
            Some(lost()),
            false,
            1,
            Some(EndReason::Error),
        ),
    ] {
        let tree = FakeTree::of([]);
        tree.in_its_own_process(1, false);
        // Nobody waits for it to end.
        tree.turn.send_replace(true);
        tree.ended.store(ends, Ordering::SeqCst);
        let mut session: Arc<dyn SessionHandle> = tree;
        let manager = Arc::new(Where::default());
        let shared = surface(&manager, None);
        let attended = attended_on(shared, &manager, &mut session, signals());
        attended.shared.app().quit = quit;
        attended.shared.app().parting = parting;
        let case = format!("{parting:?} {failure:?} {ends}");
        let went = within(leaves(attended, failure)).await;
        assert_eq!(went, Ok(code), "{case}");
        assert_eq!(
            manager.closed().len(),
            usize::from(left.is_none()),
            "{case}"
        );
        assert_eq!(manager.left(), Vec::from_iter(left), "{case}");
    }
}

/// A quick `/quit` can come before the session that a command opened is on screen. That one
/// ends too, unless something goes on in it or somebody else shows it.
#[tokio::test(start_paused = true)]
async fn quitting_ends_a_session_that_was_opened_and_not_shown_yet_when_it_is_at_rest() {
    for (surfaces, empty, quit, ends) in [
        (1, true, true, true),
        (1, false, true, false),
        (2, true, true, false),
        // The terminal was lost, so nobody asked for an end.
        (1, true, false, false),
    ] {
        let shown = FakeTree::of([]);
        shown.in_its_own_process(1, true);
        let mut session: Arc<dyn SessionHandle> = shown;
        let opened = FakeTree::of([]);
        opened.in_its_own_process(surfaces, empty);
        let manager = Arc::new(Where::default());
        let shared = surface(&manager, None);
        shared.keep_unshown(opened);
        let attended = attended_on(shared, &manager, &mut session, Signals::none());
        attended.shared.app().quit = quit;
        within(leaves(attended, None)).await.expect("it leaves");
        let case = format!("{surfaces} surfaces, empty: {empty}, quit: {quit}");
        let closed = usize::from(quit) + usize::from(ends);
        assert_eq!(manager.closed().len(), closed, "{case}");
        assert_eq!(manager.left().len(), 2 - closed, "{case}");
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
    attended.shared.app().person = Some(servo_agent_plugin_sdk::CallId::new("call"));
    attended.shared.quit();
    decided(&mut attended).await;
    assert_eq!(
        asked_about(&attended).as_deref(),
        Some("Still running: 1 command")
    );
}

/// A session that can go on without its surface is ended by a person who quits, and by
/// nothing that merely takes the surface away.
#[tokio::test(start_paused = true)]
async fn only_a_person_who_quits_ends_the_session() {
    let lost = || Error::Other("the terminal is gone".to_owned());
    for (signals, quit, failure, busy, ended, left) in [
        (Signals::none(), true, None, true, 1, None),
        (Signals::none(), true, None, false, 1, None),
        (
            Signals::raised(),
            true,
            None,
            true,
            0,
            Some(EndReason::Interrupted),
        ),
        (
            Signals::none(),
            false,
            None,
            false,
            0,
            Some(EndReason::Completed),
        ),
        (
            Signals::none(),
            false,
            Some(lost()),
            true,
            0,
            Some(EndReason::Error),
        ),
        (
            Signals::none(),
            true,
            Some(lost()),
            true,
            0,
            Some(EndReason::Error),
        ),
    ] {
        let tree = FakeTree::of([]);
        tree.turn.send_replace(busy);
        let mut session: Arc<dyn SessionHandle> = tree;
        let manager = Arc::new(Where::default());
        let shared = surface(&manager, None);
        let attended = attended_on(shared, &manager, &mut session, signals);
        attended.shared.app().quit = quit;
        leaves(attended, failure)
            .await
            .expect("it says how it went");
        assert_eq!(manager.closed().len(), ended);
        assert_eq!(manager.left(), Vec::from_iter(left));
    }
}

/// With the keys gone the turn is given its time, but not past a signal: nobody is left to
/// see it end.
#[tokio::test(start_paused = true)]
async fn a_signal_ends_the_wait_for_a_turn_nobody_sees() {
    for (signal, turn, code, reason) in [
        (1, 2, 3, EndReason::Interrupted),
        (3, 2, 0, EndReason::Completed),
    ] {
        let tree = FakeTree::of([]);
        tree.turn.send_replace(true);
        let mut session: Arc<dyn SessionHandle> = tree.clone();
        let manager = Arc::new(Where::default());
        let shared = surface(&manager, None);
        let attended = attended_on(shared, &manager, &mut session, Signals::none());
        let signals = Arc::clone(&attended.signals);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(signal)).await;
            signals.raise();
        });
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(turn)).await;
            tree.turn.send_replace(false);
        });
        assert_eq!(leaves(attended, None).await.expect("it leaves"), code);
        assert_eq!(manager.left(), [reason]);
    }
}

/// Two watchers hear the signal that ends that wait: the surface's, and the one with which a
/// person who is tired of waiting ends the process. The session is given back first.
#[tokio::test]
async fn the_signal_that_ends_the_wait_does_not_end_the_process() {
    let tree = FakeTree::of([]);
    tree.turn.send_replace(true);
    let mut session: Arc<dyn SessionHandle> = tree;
    let manager = Arc::new(Where::default());
    let shared = surface(&manager, None);
    let attended = attended_on(shared, &manager, &mut session, Signals::none());
    let signals = Arc::clone(&attended.signals);
    tokio::spawn(async move {
        // The waiting has begun, and with it the handler that keeps this process alive.
        tokio::time::sleep(Duration::from_millis(50)).await;
        let hung_up = tokio::process::Command::new("kill")
            .args(["-HUP", &std::process::id().to_string()])
            .status();
        assert!(hung_up.await.expect("kill runs").success());
        tokio::time::sleep(Duration::from_millis(50)).await;
        signals.raise();
    });
    assert_eq!(leaves(attended, None).await, Ok(3));
    assert_eq!(manager.left(), [EndReason::Interrupted]);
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
        .follow(&attended.shared.app(), attended.session, None);
    let news = within(attended.agents.next()).await;
    assert!(attended.agents.heard(&mut attended.shared.app(), news));
    let ask = {
        let mut app = attended.shared.app();
        let press = |app: &mut App, code| {
            crate::agents::fake::frame(app, 120, 24);
            app.caught_up();
            app.key(KeyEvent::new(code, KeyModifiers::NONE))
        };
        press(&mut app, KeyCode::Char('x'));
        press(&mut app, KeyCode::Down);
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

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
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
        let kind = servo_agent_plugin_sdk::NoticeKind::Compaction;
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

/// A line waiting in `shared`, as it was typed.
pub(super) fn hold(shared: &Shared, text: &str) {
    shared.app().waiting.push(crate::held::Line {
        draft: crate::input::Draft {
            text: text.to_owned(),
            ..crate::input::Draft::default()
        },
        alternate: false,
    });
}

/// What the field holds, what still waits, and what Up would bring back, newest last.
pub(super) fn given_back(shared: &Shared) -> (String, Vec<String>, Vec<String>) {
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

    let manager = failing();
    let shared = surface(&manager, None);
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");
    shared.app().echoed(&naming());
    hold(&shared, "then this");

    send_skills(&shared, &mut session, &manager, false).await;

    let (field, waiting, _) = given_back(&shared);
    assert_eq!(
        (field.as_str(), waiting.len()),
        ("use /okf on @notes.txt\nthen this", 0),
        "both are words, so both are in the field in their order"
    );
}

/// A `!` line the session would not run is a line that failed: what was sent after it stays
/// unsent.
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
    let said = match attended.shared.app().blocks.last() {
        Some(Block::Note { text, .. }) => text.clone(),
        _ => String::new(),
    };
    assert_eq!(said, unsent("the command above failed"));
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
