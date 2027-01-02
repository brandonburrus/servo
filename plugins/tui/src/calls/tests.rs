//! The whole surface on a session that takes its time to answer.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyModifiers};
use servo_agent_plugin_sdk::protocol::ExecOutcome;
use servo_agent_plugin_sdk::{
    CommittedPayload, ContentPart, Denial, EndReason, Error, Escalation, FrontendServices, MsgId,
    PermissionCause, PermissionItem, PermissionMode, PermissionVerdict, TurnId, TurnReason,
};
use tokio::time::Instant;

use super::Kind;
use crate::agents::fake::FakeTree;
use crate::opening::tests::{Desk, Step, settled, unrun, unsent};

/// A surface on a session whose first turn, `go`, is running.
async fn working() -> Desk {
    let desk = Desk::new();
    desk.shared.replace_slash_commands(Vec::new());
    desk.host.goes_on();
    desk.ready().await;
    desk.sends("go");
    desk.until("sent", |desk| desk.host.took() == ["go"]).await;
    desk.host.session().begins();
    desk.until("running", |desk| desk.shared.app().turn.is_some())
        .await;
    desk
}

impl Desk {
    /// Wait until the session has heard of `call`.
    async fn asks(&self, call: &str) {
        self.until(call, |desk| asked(desk.host.session(), call) > 0)
            .await;
    }

    /// Show a new session in place of the one that is up, and answer with it.
    async fn is_put_away(&self) -> Arc<FakeTree> {
        let next = FakeTree::of([]);
        *self.host.other.lock().expect("not poisoned") = Some(Arc::clone(&next));
        self.host.open.comes_to(Ok(()));
        self.sends("/new");
        self.until("closed", |desk| !desk.host.closed().is_empty())
            .await;
        next
    }

    /// The surface answers its keys and its clock.
    async fn is_live(&self, typed: &str) {
        let drawn = self.shared.drawn().len();
        self.writes(typed);
        self.shows(typed).await;
        assert!(self.shared.drawn().len() > drawn, "a frame shows it");
    }
}

/// How often `session` heard of `call`.
fn asked(session: &Arc<FakeTree>, call: &str) -> usize {
    session
        .heard()
        .iter()
        .filter(|heard| *heard == call)
        .count()
}

/// A person who wants the turn stopped is not made to wait for what they said before.
#[tokio::test(start_paused = true)]
async fn an_interrupt_is_not_delayed_by_a_call_that_is_not_answered() {
    let desk = working().await;
    let session = Arc::clone(desk.host.session());
    session.sits_on("steer be quick");
    desk.sends("be quick");
    desk.asks("steer be quick").await;

    desk.is_live("half a line").await;
    desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
    desk.asks("interrupt").await;
    assert_eq!(asked(&session, "steer be quick"), 1);
}

fn took(session: &FakeTree) -> Vec<String> {
    session.took.lock().expect("not poisoned").clone()
}

/// The lines in the steering dock, oldest first.
fn steering(desk: &Desk) -> Vec<String> {
    let app = desk.shared.app();
    let steering = app.queue.steering().into_iter();
    steering.map(|line| line.text().to_owned()).collect()
}

/// The turn read `text`, which was steered into it.
fn read(session: &FakeTree, text: &str) {
    session.commit(CommittedPayload::UserMessage {
        keyed: Vec::new(),
        typed: None,
        drafted: false,
        msg_id: MsgId::from(text),
        content: vec![ContentPart::Text {
            text: text.to_owned(),
        }],
        steered: true,
        queue_id: None,
    });
}

#[tokio::test(start_paused = true)]
async fn two_steers_reach_the_session_in_the_order_they_were_sent() {
    let desk = working().await;
    let session = Arc::clone(desk.host.session());
    session.sits_on("steer first");
    session.sits_on("steer second");
    desk.sends("first");
    desk.sends("second");
    desk.asks("steer second").await;
    let mut steers = session.heard();
    steers.retain(|heard| heard.starts_with("steer"));
    assert_eq!(steers, ["steer first", "steer second"]);

    session.answers("steer first", Ok(()));
    session.answers("steer second", Ok(()));
    desk.until("taken", |_| took(&session).len() == 3).await;
    assert_eq!(took(&session), ["go", "first", "second"]);
    assert_eq!(steering(&desk), ["first", "second"]);
}

/// A line that left the field and is nowhere to be seen reads as one that was lost.
#[tokio::test(start_paused = true)]
async fn a_steer_is_in_the_dock_from_the_moment_it_is_sent() {
    let desk = working().await;
    let session = Arc::clone(desk.host.session());
    session.sits_on("steer be quick");
    desk.sends("be quick");
    desk.asks("steer be quick").await;
    desk.draft_is("").await;
    desk.shows("be quick").await;

    session.answers("steer be quick", Ok(()));
    desk.until("booked", |desk| steering(desk) == ["be quick"])
        .await;
    settled().await;
    assert_eq!(desk.screen().matches("be quick").count(), 1);
    read(&session, "be quick");
    desk.until("read", |desk| steering(desk).is_empty()).await;
}

/// The answer to a steer and the turn reading it can come in the same moment, and a line
/// booked behind the message that read it would wait in the dock for good.
#[tokio::test(start_paused = true)]
async fn a_steered_line_leaves_the_dock_with_the_message_that_read_it() {
    let desk = working().await;
    let session = Arc::clone(desk.host.session());
    for nth in 0..12 {
        let line = format!("line {nth}");
        session.sits_on(&format!("steer {line}"));
        desk.sends(&line);
        desk.asks(&format!("steer {line}")).await;
        session.answers(&format!("steer {line}"), Ok(()));
        read(&session, &line);
        desk.shows(&line).await;
        settled().await;
        assert!(steering(&desk).is_empty(), "{:?}", steering(&desk));
    }
}

#[tokio::test(start_paused = true)]
async fn a_steer_the_session_refuses_is_reported() {
    let desk = working().await;
    let session = Arc::clone(desk.host.session());
    session.sits_on("steer be quick");
    desk.sends("be quick");
    desk.asks("steer be quick").await;
    session.answers(
        "steer be quick",
        Err(Error::Other("no more room".to_owned())),
    );
    desk.shows("no more room").await;
    assert!(steering(&desk).is_empty());
}

/// A line the session would not take is in the prompt, ahead of what the person has begun
/// since, and the turn it was meant for goes on.
#[tokio::test(start_paused = true)]
async fn a_steer_the_session_refuses_gives_its_line_back() {
    let desk = working().await;
    let session = Arc::clone(desk.host.session());
    session.sits_on("steer be quick");
    session.sits_on("steer use tabs");
    desk.sends("be quick");
    desk.sends("use tabs");
    desk.asks("steer use tabs").await;
    desk.writes("then the");
    session.answers("steer use tabs", Ok(()));
    settled().await;

    session.answers(
        "steer be quick",
        Err(Error::Other("no more room".to_owned())),
    );
    desk.draft_is("be quick\nthen the").await;
    assert_eq!(desk.notices(), [unsent("of the error above")]);
    desk.shows("no more room").await;
    desk.shows("retry the steer once the turn is running").await;
    assert_eq!(steering(&desk), ["use tabs"], "the other was taken");
    assert!(desk.busy(), "the turn goes on");
    assert!(
        desk.recall()
            .ends_with(&["be quick", "use tabs"].map(str::to_owned))
    );

    desk.writes(" docs");
    session.answers("steer be quick\nthen the docs", Ok(()));
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.until("sent again", |_| {
        took(&session).contains(&"be quick\nthen the docs".to_owned())
    })
    .await;
}

/// What an old session has to say is not the new one's: its person asked for another.
#[tokio::test(start_paused = true)]
async fn a_steer_that_fails_after_the_session_was_put_away_says_nothing_in_the_next() {
    let desk = working().await;
    let session = Arc::clone(desk.host.session());
    session.sits_on("steer be quick");
    desk.sends("be quick");
    desk.asks("steer be quick").await;

    let next = desk.is_put_away().await;
    session.answers(
        "steer be quick",
        Err(Error::Other("no more room".to_owned())),
    );
    settled().await;
    desk.sends("start over");
    desk.until("sent", |_| took(&next) == ["start over"]).await;
    let screen = desk.screen();
    assert!(!screen.contains("no more room"), "{screen}");
    assert!(steering(&desk).is_empty());
}

/// Put up the box that `asked` asks for, read by the person to its end.
async fn asks_the_person(desk: &Desk, asked: CommittedPayload) {
    desk.host.session().commit(asked);
    // A choice can be taken once a frame has shown it.
    settled().await;
    assert!(desk.shared.app().read_the_box(), "{}", desk.screen());
}

fn approval() -> CommittedPayload {
    CommittedPayload::ApprovalRequested {
        approval_id: "apr_1".into(),
        call_id: "call_1".into(),
        detail: Escalation::new(
            Some(1),
            vec![Denial::new("file-write-create", "/opt/out/a")],
            None,
        ),
    }
}

fn question() -> CommittedPayload {
    CommittedPayload::QuestionRequested {
        question_id: "que_1".into(),
        call_id: "call_1".into(),
        question: "Which one?".to_owned(),
        title: None,
        choices: vec!["This".to_owned(), "That".to_owned()],
        multiple: false,
        allow_blank: false,
        own_words: false,
        look: servo_agent_plugin_sdk::QuestionLook::default(),
        page: None,
        agent: None,
        steps: Vec::new(),
        later: false,
    }
}

fn permission() -> CommittedPayload {
    let cause = PermissionCause::mode(PermissionMode::Manual, None);
    let words = ["git", "push"].map(|word| Some(word.to_owned()));
    CommittedPayload::PermissionRequested {
        permission_id: "perm_1".into(),
        call_id: None,
        line: "git push".to_owned(),
        items: vec![PermissionItem::command(
            words.to_vec(),
            PermissionVerdict::Ask,
            cause,
        )],
        unreadable: None,
        rerun: false,
        agent: None,
        shell: None,
        view: None,
    }
}

/// What a box was answered with goes to the session once, however long it takes there, and
/// the person has the keys back at once.
#[tokio::test(start_paused = true)]
async fn an_answer_to_a_box_is_sent_once_and_does_not_hold_the_loop() {
    for (asked_for, answer, after) in [
        (approval(), "apr_1 deny", None),
        (
            question(),
            r#"que_1 AnsweredChoices { choices: ["This"], context: None }"#,
            None,
        ),
        (
            permission(),
            "perm_1 Once",
            Some("perm_1 Deny { reason: None, keyed: [] }"),
        ),
    ] {
        let desk = working().await;
        let session = Arc::clone(desk.host.session());
        session.sits_on(answer);
        asks_the_person(&desk, asked_for).await;
        if after.is_some() {
            // The first choice refuses.
            desk.press(KeyCode::Down, KeyModifiers::NONE);
        }
        desk.press(KeyCode::Enter, KeyModifiers::NONE);
        desk.asks(answer).await;
        desk.press(KeyCode::Enter, KeyModifiers::NONE);
        desk.is_live("half a line").await;

        let gone = Error::Invalid("nobody waits for it".to_owned());
        session.answers(answer, Err(gone));
        desk.shows("nobody waits for it").await;
        desk.shows("no longer pending").await;
        settled().await;
        let mut sent = session.heard();
        sent.retain(|call| call.contains("_1 "));
        let expected: Vec<&str> = std::iter::once(answer).chain(after).collect();
        assert_eq!(sent, expected);
    }
}

/// A question is refused where it was asked when its answer is not taken, and the session
/// that is up by then hears nothing of either.
#[tokio::test(start_paused = true)]
async fn an_answer_that_was_not_taken_is_not_the_next_sessions() {
    let desk = working().await;
    let session = Arc::clone(desk.host.session());
    session.sits_on("perm_1 Once");
    asks_the_person(&desk, permission()).await;
    desk.press(KeyCode::Down, KeyModifiers::NONE);
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.asks("perm_1 Once").await;

    let next = desk.is_put_away().await;
    let gone = Error::Invalid("nobody waits for it".to_owned());
    session.answers("perm_1 Once", Err(gone));
    desk.asks("perm_1 Deny { reason: None, keyed: [] }").await;
    settled().await;
    assert!(!next.heard().iter().any(|call| call.contains("perm_1")));
    let screen = desk.screen();
    assert!(!screen.contains("nobody waits for it"), "{screen}");
}

/// Each press moves on from the mode the one before it chose, and not from the one the
/// session was in when it was pressed.
#[tokio::test(start_paused = true)]
async fn the_mode_key_moves_a_mode_for_each_press_on_a_slow_session() {
    let desk = working().await;
    let session = Arc::clone(desk.host.session());
    session.sits_on("mode Auto");
    desk.press(KeyCode::Char('p'), KeyModifiers::CONTROL);
    desk.asks("mode Auto").await;
    desk.press(KeyCode::Char('p'), KeyModifiers::CONTROL);
    desk.is_live("half a line").await;
    assert_eq!(asked(&session, "mode Manual"), 0, "the first is not over");

    session.answers("mode Auto", Ok(()));
    desk.asks("mode Manual").await;
    settled().await;
    assert_eq!(asked(&session, "mode Auto"), 1);
    assert_eq!(desk.shared.app().mode, PermissionMode::Manual);
}

/// A prompt sent after the mode key was pressed runs in the mode it chose. When the
/// session does not take the mode, the prompt comes back instead of running in the old one.
#[tokio::test(start_paused = true)]
async fn a_line_sent_after_the_mode_key_waits_for_the_mode() {
    for (answer, sent, draft) in [
        (Ok(()), vec!["go", "push it"], ""),
        (
            Err(Error::Other("the log is full".to_owned())),
            vec!["go"],
            "push it",
        ),
    ] {
        let desk = working().await;
        let session = Arc::clone(desk.host.session());
        session.sits_on("mode Auto");
        desk.press(KeyCode::Char('p'), KeyModifiers::CONTROL);
        desk.asks("mode Auto").await;
        desk.sends("push it");
        settled().await;
        assert_eq!(took(&session), ["go"]);
        desk.shows("push it").await;

        let refused = answer.is_err();
        session.answers("mode Auto", answer);
        settled().await;
        assert_eq!(took(&session), sent);
        assert_eq!(desk.shared.app().input.text(), draft);
        assert_eq!(desk.screen().contains("the log is full"), refused);
        assert_eq!(desk.waiting(), 0);
        let back = refused.then(|| unsent("of the error above"));
        assert_eq!(desk.notices(), Vec::from_iter(back));
    }
}

/// What the status row says of the permissions is asked for after an event, a turn, and a
/// command, and none of them waits for it.
#[tokio::test(start_paused = true)]
async fn the_permissions_are_asked_for_without_holding_the_loop() {
    let desk = working().await;
    let session = Arc::clone(desk.host.session());
    session.sits_on("permissions");
    let asks = |desk: &Desk| asked(desk.host.session(), "permissions");

    let before = asks(&desk);
    session.commit(CommittedPayload::PermissionModeChanged {
        mode: PermissionMode::Manual,
    });
    desk.until("asked after the event", |desk| asks(desk) > before)
        .await;
    desk.is_live("alpha").await;

    session.finish_turn(TurnReason::Completed);
    desk.until("over", |desk| !desk.shared.app().status.busy())
        .await;
    desk.is_live("beta").await;

    desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
    desk.sends("/help quit");
    desk.until("the command ran", |desk| {
        desk.recall().contains(&"/help quit".to_owned())
    })
    .await;
    desk.is_live("gamma").await;

    *session.mode.lock().expect("not poisoned") = PermissionMode::Manual;
    session.answers("permissions", Ok(()));
    desk.until("landed", |desk| {
        desk.shared.app().mode == PermissionMode::Manual
    })
    .await;
    desk.until("asked every time", |desk| asks(desk) >= before + 3)
        .await;
}

/// A session that was put away can still be asked about its permissions, and they are not
/// the ones of the session on screen.
#[tokio::test(start_paused = true)]
async fn the_mode_of_a_session_that_was_put_away_is_not_shown() {
    let desk = working().await;
    let session = Arc::clone(desk.host.session());
    let before = asked(&session, "permissions");
    session.sits_on("permissions");
    session.commit(CommittedPayload::PermissionModeChanged {
        mode: PermissionMode::All,
    });
    desk.until("asked", |desk| {
        asked(desk.host.session(), "permissions") > before
    })
    .await;

    desk.is_put_away().await;
    *session.mode.lock().expect("not poisoned") = PermissionMode::Manual;
    session.answers("permissions", Ok(()));
    settled().await;
    assert_eq!(desk.shared.app().mode, PermissionMode::All);
}

/// Changes of the mode wait for each other, and one of a new session does not wait for what
/// the one before it still has to say of its own.
#[tokio::test(start_paused = true)]
async fn the_mode_key_does_not_wait_for_a_session_that_was_put_away() {
    let desk = working().await;
    let session = Arc::clone(desk.host.session());
    let before = asked(&session, "permissions");
    session.sits_on("permissions");
    session.commit(CommittedPayload::PermissionModeChanged {
        mode: PermissionMode::All,
    });
    desk.until("asked", |desk| {
        asked(desk.host.session(), "permissions") > before
    })
    .await;

    let next = desk.is_put_away().await;
    desk.press(KeyCode::Char('p'), KeyModifiers::CONTROL);
    desk.sends("push it");
    settled().await;
    assert_eq!(took(&next), ["push it"]);
    assert_eq!(asked(&next, "mode Auto"), 1);
    assert_eq!(desk.shared.app().mode, PermissionMode::Auto);
}

/// A surface on a session that has nothing to do.
async fn resting() -> Desk {
    let desk = Desk::new();
    desk.shared.replace_slash_commands(Vec::new());
    desk.host.goes_on();
    desk.ready().await;
    desk
}

/// The shell can take a while to start a command. What is typed meanwhile is for after it.
#[tokio::test(start_paused = true)]
async fn a_command_for_the_shell_starts_without_holding_the_loop() {
    let desk = resting().await;
    let session = Arc::clone(desk.host.session());
    session.sits_on("!make");
    desk.sends("!make");
    desk.asks("!make").await;
    desk.is_live("then this").await;
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    settled().await;
    assert!(took(&session).is_empty(), "{:?}", took(&session));
    desk.shows("then this").await;

    session.answers("!make", Ok(()));
    desk.until("both", |_| took(&session) == ["!make", "then this"])
        .await;
    settled().await;
    assert_eq!(asked(&session, "!make"), 1);
}

#[tokio::test(start_paused = true)]
async fn what_was_sent_behind_a_shell_command_that_did_not_start_comes_back() {
    let desk = resting().await;
    let session = Arc::clone(desk.host.session());
    session.sits_on("!make");
    desk.sends("!make");
    desk.asks("!make").await;
    desk.sends("then this");
    desk.sends("!touch mark");
    desk.until("both wait", |desk| desk.waiting() == 2).await;

    session.answers("!make", Err(Error::Other("there is no shell".to_owned())));
    desk.shows("there is no shell").await;
    desk.draft_is("then this").await;
    settled().await;
    assert!(took(&session).is_empty(), "{:?}", took(&session));
    assert!(desk.recall().contains(&"!touch mark".to_owned()));
    let why = "!make failed";
    assert_eq!(desk.notices(), [unsent(why), unrun(why)]);
}

/// What is said of one command that is back in the prompt.
fn run_back(why: &str) -> String {
    format!("1 command was not run because {why}; it is back in the prompt")
}

fn exits(code: i32) -> ExecOutcome {
    ExecOutcome::new(1, "").with_exit_code(Some(code))
}

/// How the command of the person's that is running says that it is over.
fn shell_ends(session: &FakeTree, outcome: ExecOutcome) {
    session.commit(CommittedPayload::ShellFinished {
        shell_id: "shell-1".into(),
        msg_id: MsgId::from("said"),
        command: "make".to_owned(),
        outcome,
    });
}

impl Desk {
    /// Have the command the session was sitting on start, and go on running.
    async fn starts(&self, command: &str) {
        let session = self.host.session();
        *session.exits.lock().expect("not poisoned") = None;
        session.answers(&format!("!{command}"), Ok(()));
        session.commit(CommittedPayload::ShellStarted {
            shell_id: "shell-1".into(),
            command: command.to_owned(),
            timeout_s: 120,
        });
        self.until("running", |desk| desk.shared.app().person_running())
            .await;
    }

    /// Send `lines` while `!make` is still being started.
    async fn sends_behind_a_start(&self, lines: &[&str]) {
        self.host.session().sits_on("!make");
        self.sends("!make");
        self.asks("!make").await;
        for line in lines {
            self.sends(line);
        }
        self.until("they wait", |desk| desk.waiting() == lines.len())
            .await;
    }
}

/// A command sent while another is being started waits for how that one ends, as it does
/// when both were sent before the session opened.
#[tokio::test(start_paused = true)]
async fn a_command_sent_while_another_starts_goes_only_when_that_one_succeeds() {
    let stopped = exits(0).with_interrupted(true);
    let timed_out = ExecOutcome::new(1, "").with_timed_out(true);
    let both = vec!["!make", "!deploy"];
    for (name, outcome, sent, draft, said) in [
        ("succeeded", exits(0), both, "", None),
        (
            "failed",
            exits(7),
            vec!["!make"],
            "",
            Some(unrun("!make failed")),
        ),
        (
            "stopped",
            stopped,
            vec!["!make"],
            "!deploy",
            Some(run_back("!make was cancelled")),
        ),
        (
            "timed out",
            timed_out,
            vec!["!make"],
            "!deploy",
            Some(run_back("!make failed")),
        ),
        (
            "never ran",
            ExecOutcome::new(1, ""),
            vec!["!make"],
            "!deploy",
            Some(run_back("!make failed")),
        ),
    ] {
        let desk = resting().await;
        let session = Arc::clone(desk.host.session());
        desk.sends_behind_a_start(&["!deploy"]).await;
        desk.starts("make").await;
        settled().await;
        assert_eq!(took(&session), ["!make"], "{name}: it is running");

        shell_ends(&session, outcome);
        settled().await;
        assert_eq!(took(&session), sent, "{name}");
        assert_eq!(desk.shared.app().input.text(), draft, "{name}");
        assert_eq!(desk.notices(), Vec::from_iter(said), "{name}");
        assert_eq!(desk.waiting(), 0, "{name}");
        let kept = desk.recall().contains(&"!deploy".to_owned());
        assert_eq!(kept, draft.is_empty(), "{name}");
    }
}

/// Words are for after the command too, and go however it exited, unless it was stopped.
#[tokio::test(start_paused = true)]
async fn words_sent_while_a_command_starts_wait_for_its_end() {
    let stopped = exits(0).with_interrupted(true);
    let cancelled = Some("!make was cancelled");
    for (name, outcome, sent, why) in [
        ("succeeded", exits(0), vec!["!make", "then this"], None),
        ("failed", exits(7), vec!["!make", "then this"], None),
        ("stopped", stopped, vec!["!make"], cancelled),
    ] {
        let desk = resting().await;
        let session = Arc::clone(desk.host.session());
        desk.sends_behind_a_start(&["then this"]).await;
        desk.starts("make").await;
        settled().await;
        assert_eq!(took(&session), ["!make"], "{name}: it is running");
        desk.shows("then this").await;

        shell_ends(&session, outcome);
        settled().await;
        assert_eq!(took(&session), sent, "{name}");
        let draft = why.map_or("", |_| "then this");
        assert_eq!(desk.shared.app().input.text(), draft, "{name}");
        assert_eq!(desk.notices(), Vec::from_iter(why.map(unsent)), "{name}");
        assert_eq!(desk.waiting(), 0, "{name}");
    }
}

/// Asking to leave and staying after all changes nothing for a line that waited already.
#[tokio::test(start_paused = true)]
async fn staying_after_all_leaves_a_waiting_command_behind_the_one_that_starts() {
    for (code, sent) in [(0, vec!["!make", "!deploy"]), (7, vec!["!make"])] {
        let desk = resting().await;
        let session = Arc::clone(desk.host.session());
        desk.sends_behind_a_start(&["!deploy"]).await;
        desk.sends("/quit");
        desk.shows("Still running: 1 command").await;
        desk.press(KeyCode::Esc, KeyModifiers::NONE);
        desk.until("stays", |desk| desk.shared.app().leaving.is_none())
            .await;
        assert_eq!(desk.waiting(), 1);

        desk.starts("make").await;
        shell_ends(&session, exits(code));
        settled().await;
        assert_eq!(took(&session), sent, "{code}");
        let said = (code != 0).then(|| unrun("!make failed"));
        assert_eq!(desk.notices(), Vec::from_iter(said), "{code}");
        assert_eq!(desk.waiting(), 0, "{code}");
    }
}

/// A command behind a mode change also waits for the turn that is running, which can end
/// before the session takes the mode and after it.
#[tokio::test(start_paused = true)]
async fn a_command_behind_a_mode_change_goes_only_when_the_running_turn_completes() {
    let cancelled = Some("the turn above was cancelled");
    for (reason, sent, why) in [
        (TurnReason::Completed, vec!["go", "!make"], None),
        (TurnReason::Interrupted, vec!["go"], cancelled),
        (TurnReason::Error, vec!["go"], Some("the turn above failed")),
    ] {
        for mode_first in [true, false] {
            let desk = working().await;
            let session = Arc::clone(desk.host.session());
            session.sits_on("mode Auto");
            desk.press(KeyCode::Char('p'), KeyModifiers::CONTROL);
            desk.asks("mode Auto").await;
            desk.sends("!make");
            desk.until("waits", |desk| desk.waiting() == 1).await;
            if mode_first {
                session.answers("mode Auto", Ok(()));
                settled().await;
                assert_eq!(took(&session), ["go"], "the turn is running");
                session.finish_turn(reason);
            } else {
                session.finish_turn(reason);
                settled().await;
                assert_eq!(took(&session), ["go"], "the mode is not settled");
                session.answers("mode Auto", Ok(()));
            }
            settled().await;
            assert_eq!(took(&session), sent, "{reason:?} {mode_first}");
            let draft = why.map_or("", |_| "!make");
            assert_eq!(desk.shared.app().input.text(), draft, "{reason:?}");
            let said = Vec::from_iter(why.map(run_back));
            assert_eq!(desk.notices(), said, "{reason:?} {mode_first}");
            assert_eq!(desk.waiting(), 0, "{reason:?} {mode_first}");
        }
    }
}

/// Words behind a mode change would have joined the turn that was running, so they are not
/// a turn of their own once it was stopped.
#[tokio::test(start_paused = true)]
async fn words_behind_a_mode_change_come_back_when_the_turn_they_were_for_is_stopped() {
    let desk = working().await;
    let session = Arc::clone(desk.host.session());
    session.sits_on("mode Auto");
    desk.press(KeyCode::Char('p'), KeyModifiers::CONTROL);
    desk.asks("mode Auto").await;
    desk.sends("and this");
    desk.until("waits", |desk| desk.waiting() == 1).await;
    session.finish_turn(TurnReason::Interrupted);
    session.answers("mode Auto", Ok(()));
    desk.draft_is("and this").await;
    settled().await;
    assert_eq!(took(&session), ["go"]);
    assert_eq!(desk.notices(), [unsent("the turn above was cancelled")]);
}

/// The person's own command is as much ahead of a line behind a mode change as a turn is.
#[tokio::test(start_paused = true)]
async fn a_command_behind_a_mode_change_goes_only_when_the_running_command_succeeds() {
    for (code, sent) in [(0, vec!["!make", "!deploy"]), (7, vec!["!make"])] {
        let desk = resting().await;
        let session = Arc::clone(desk.host.session());
        desk.sends_behind_a_start(&[]).await;
        desk.starts("make").await;
        session.sits_on("mode Auto");
        desk.press(KeyCode::Char('p'), KeyModifiers::CONTROL);
        desk.asks("mode Auto").await;
        desk.sends("!deploy");
        desk.until("waits", |desk| desk.waiting() == 1).await;
        session.answers("mode Auto", Ok(()));
        settled().await;
        shell_ends(&session, exits(code));
        settled().await;
        assert_eq!(took(&session), sent, "{code}");
        let said = (code != 0).then(|| unrun("!make failed"));
        assert_eq!(desk.notices(), Vec::from_iter(said), "{code}");
        assert_eq!(desk.waiting(), 0, "{code}");
    }
}

/// A command that was refused beside the one that runs is not the one that was stopped.
#[tokio::test(start_paused = true)]
async fn a_command_that_comes_back_is_not_said_to_be_behind_one_that_never_went() {
    let desk = resting().await;
    let session = Arc::clone(desk.host.session());
    desk.sends_behind_a_start(&[]).await;
    desk.starts("make").await;
    desk.sends("!later");
    desk.shows("A turn is running").await;
    for _ in "!later".chars() {
        desk.press(KeyCode::Backspace, KeyModifiers::NONE);
    }
    session.sits_on("mode Auto");
    desk.press(KeyCode::Char('p'), KeyModifiers::CONTROL);
    desk.asks("mode Auto").await;
    desk.sends("!deploy");
    desk.until("waits", |desk| desk.waiting() == 1).await;
    session.answers("mode Auto", Ok(()));
    shell_ends(&session, exits(0).with_interrupted(true));
    desk.draft_is("!deploy").await;
    assert_eq!(desk.notices(), [run_back("!make was cancelled")]);
}

/// What was sent after the mode key was meant for the mode that was refused, and what was
/// waiting before it was not.
#[tokio::test(start_paused = true)]
async fn a_refused_mode_gives_back_only_what_was_sent_after_the_key() {
    let desk = Desk::new();
    desk.shared.replace_slash_commands(Vec::new());
    let session = Arc::clone(desk.host.session());
    desk.sends("first");
    desk.sends("second");
    desk.until("both wait", |desk| desk.waiting() == 2).await;
    desk.host.goes_on();
    desk.ready().await;
    desk.until("first", |_| took(&session) == ["first"]).await;

    session.sits_on("mode Auto");
    desk.press(KeyCode::Char('p'), KeyModifiers::CONTROL);
    desk.asks("mode Auto").await;
    desk.sends("after the key");
    desk.until("both wait", |desk| desk.waiting() == 2).await;
    session.answers("mode Auto", Err(Error::Other("the log is full".to_owned())));
    desk.draft_is("after the key").await;
    assert_eq!(desk.notices(), [unsent("of the error above")]);
    assert_eq!(desk.waiting(), 1);

    session.finish_turn(TurnReason::Completed);
    settled().await;
    assert_eq!(took(&session), ["first", "second"]);
}

/// The same for a line sent after asking to leave, when the person stays.
#[tokio::test(start_paused = true)]
async fn the_question_about_leaving_gives_back_only_what_was_sent_after_asking() {
    let desk = resting().await;
    let session = Arc::clone(desk.host.session());
    session.turn.send_replace(true);
    desk.sends_behind_a_start(&["!deploy"]).await;
    desk.sends("/quit");
    desk.sends("one more thing");
    desk.until("both wait", |desk| desk.waiting() == 2).await;
    desk.shows("Still running: 1 command").await;
    assert_eq!(desk.shared.app().input.text(), "one more thing");
    assert_eq!(desk.notices(), [unsent("you asked to quit")]);
    assert_eq!(desk.waiting(), 1);
}

/// What makes a call, and what the session hears of it.
type Making = (fn(&Desk), &'static str);

/// How a call of `kind` is made and what the session hears of it, when a line sent after it
/// waits for it. A command is not the session's to refuse: `frontend::command` tests those.
fn holds_lines(kind: Kind) -> Option<Making> {
    match kind {
        Kind::Refresh | Kind::Ask | Kind::Command | Kind::Close => None,
        Kind::Mode => Some((
            |desk| desk.press(KeyCode::Char('p'), KeyModifiers::CONTROL),
            "mode Auto",
        )),
        Kind::Shell => Some((|desk| desk.sends("!make"), "!make")),
    }
}

/// Every call that holds lines back gives a command back when the session refuses it.
#[tokio::test(start_paused = true)]
async fn a_command_behind_a_call_that_is_refused_is_not_run() {
    for kind in [
        Kind::Refresh,
        Kind::Ask,
        Kind::Mode,
        Kind::Shell,
        Kind::Close,
    ] {
        let held = holds_lines(kind);
        assert_eq!(kind.ahead(None).is_some(), held.is_some(), "{kind:?}");
        let Some((make, call)) = held else {
            continue;
        };
        let desk = resting().await;
        let session = Arc::clone(desk.host.session());
        session.sits_on(call);
        make(&desk);
        desk.asks(call).await;
        desk.sends("!deploy");
        desk.until("waits", |desk| desk.waiting() == 1).await;

        session.answers(call, Err(Error::Other("the log is full".to_owned())));
        desk.draft_is("!deploy").await;
        settled().await;
        assert!(took(&session).is_empty(), "{kind:?}: {:?}", took(&session));
    }
}

/// Jobs are given time to end before they are killed, and nobody waits for that.
#[tokio::test(start_paused = true)]
async fn jobs_are_stopped_without_holding_the_loop() {
    for (answer, left) in [
        (Ok(()), 0),
        (Err(Error::Other("one would not die".to_owned())), 2),
    ] {
        let desk = resting().await;
        let session = Arc::clone(desk.host.session());
        session.jobs.store(2, Ordering::SeqCst);
        desk.until("counted", |desk| desk.shared.app().background_jobs == 2)
            .await;
        session.sits_on("stop jobs");
        desk.press(KeyCode::Esc, KeyModifiers::NONE);
        settled().await;
        desk.shared.app().read_the_box();
        desk.press(KeyCode::Enter, KeyModifiers::NONE);
        desk.asks("stop jobs").await;
        desk.is_live("half a line").await;

        let refused = answer.is_err();
        session.answers("stop jobs", answer);
        settled().await;
        assert_eq!(desk.shared.app().background_jobs, left);
        let screen = desk.screen();
        assert_eq!(screen.contains("could not force-stop"), refused, "{screen}");
        assert_eq!(asked(&session, "stop jobs"), 1);
    }
}

impl Desk {
    fn busy(&self) -> bool {
        self.shared.app().status.busy()
    }

    async fn rests(&self) {
        self.until("at rest", |desk| !desk.busy()).await;
    }

    /// End the turn without the event that closes it, which a log that cannot be written
    /// drops.
    fn ends_unsaid(&self, reason: TurnReason) {
        let session = self.host.session();
        *session.ends.lock().expect("not poisoned") = reason;
        session.turn.send_replace(false);
    }
}

fn note(session: &FakeTree) {
    session.commit(CommittedPayload::ReasoningChanged {
        reasoning_effort: None,
    });
}

/// The last events of a turn are still collected once it is over, and the person watches
/// and types meanwhile. However many keep coming, the turn is over after two seconds.
#[tokio::test(start_paused = true)]
async fn a_turn_whose_close_never_arrives_settles_in_two_seconds_with_frames_drawn() {
    let desk = working().await;
    let began = Instant::now();
    desk.ends_unsaid(TurnReason::Completed);
    for letter in "typing away".chars() {
        let frames = desk.shared.drawn().len();
        desk.writes(&letter.to_string());
        note(desk.host.session());
        tokio::time::sleep(Duration::from_millis(160)).await;
        assert!(desk.busy(), "over after {:?}", began.elapsed());
        let drawn = desk.shared.drawn().len() - frames;
        assert!(drawn >= 2, "{drawn} frames after {:?}", began.elapsed());
    }
    assert!(desk.screen().contains("typing away"), "{}", desk.screen());

    while desk.busy() {
        note(desk.host.session());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let took = began.elapsed();
    assert!(took >= Duration::from_secs(2), "{took:?}");
    assert!(took < Duration::from_millis(2100), "{took:?}");
}

/// The wait is for events that are on their way, and it ends as soon as none are.
#[tokio::test(start_paused = true)]
async fn a_turn_settles_at_its_close_or_once_nothing_more_is_said() {
    let desk = working().await;
    let began = Instant::now();
    desk.ends_unsaid(TurnReason::Completed);
    desk.rests().await;
    let waited = began.elapsed();
    assert!(waited >= Duration::from_millis(250), "{waited:?}");
    assert!(waited < Duration::from_millis(350), "{waited:?}");

    let desk = working().await;
    let began = Instant::now();
    desk.ends_unsaid(TurnReason::Completed);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(desk.busy());
    desk.sends("and this");
    desk.until("it waits", |desk| desk.waiting() == 1).await;
    let session = Arc::clone(desk.host.session());
    session.commit(CommittedPayload::TurnFinished {
        turn_id: TurnId::new("turn"),
        reason: TurnReason::Completed,
        stopped_by: None,
    });
    desk.until("sent", |_| took(&session) == ["go", "and this"])
        .await;
    let waited = began.elapsed();
    assert!(waited < Duration::from_millis(150), "{waited:?}");
}

/// The turn is over and nothing on screen says so yet, so a line sent now can neither
/// steer it nor be sure of going behind it. It waits to hear how the turn went.
#[tokio::test(start_paused = true)]
async fn a_line_sent_while_a_turn_settles_goes_only_when_it_went_well() {
    for (reason, unsaid, sent, why) in [
        (TurnReason::Completed, None, vec!["go", "and this"], None),
        (
            TurnReason::Interrupted,
            None,
            vec!["go"],
            Some("the turn above was cancelled"),
        ),
        (
            TurnReason::Error,
            None,
            vec!["go"],
            Some("the turn above failed"),
        ),
        (
            TurnReason::Completed,
            Some("the session is gone"),
            vec!["go"],
            Some("the turn above did not report success"),
        ),
    ] {
        let desk = working().await;
        let session = Arc::clone(desk.host.session());
        *session.unsaid.lock().expect("not poisoned") = unsaid.map(str::to_owned);
        desk.ends_unsaid(reason);
        tokio::time::sleep(Duration::from_millis(50)).await;
        desk.sends("and this");
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(took(&session), ["go"], "{reason:?}: it is not settled");
        assert_eq!(desk.waiting(), 1, "{reason:?}");
        desk.shows("and this").await;

        settled().await;
        assert_eq!(took(&session), sent, "{reason:?}");
        let draft = why.map_or("", |_| "and this");
        assert_eq!(desk.shared.app().input.text(), draft, "{reason:?}");
        assert_eq!(desk.notices(), Vec::from_iter(why.map(unsent)));
        assert_eq!(desk.waiting(), 0, "{reason:?}");
    }
}

/// Leaving does not wait for a turn to settle, and still says how it went.
#[tokio::test(start_paused = true)]
async fn leaving_while_a_turn_settles_exits_on_how_it_ended() {
    for (reason, unsaid, code) in [
        (TurnReason::Completed, None, 0),
        (TurnReason::Error, None, 1),
        (TurnReason::Completed, Some("the session is gone"), 1),
    ] {
        let desk = working().await;
        *desk.host.session().unsaid.lock().expect("not poisoned") = unsaid.map(str::to_owned);
        desk.ends_unsaid(reason);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let began = Instant::now();
        desk.sends("/quit");
        desk.until("gone", |desk| desk.shared.gone()).await;
        let took = began.elapsed();
        assert!(took < Duration::from_millis(150), "{took:?}");
        assert_eq!(desk.ends().await, Ok(code), "{reason:?}");
    }
}

/// A session at rest may still have to say how the line that was let go ended. It is given
/// the time to, and the person goes on typing, behind what waits already.
#[tokio::test(start_paused = true)]
async fn hearing_how_a_held_line_ended_does_not_hold_the_loop() {
    let desk = working().await;
    let session = Arc::clone(desk.host.session());
    *session.exits.lock().expect("not poisoned") = None;
    session.sits_on("mode Auto");
    desk.press(KeyCode::Char('p'), KeyModifiers::CONTROL);
    desk.asks("mode Auto").await;
    desk.sends("!make");
    desk.sends("then this");
    desk.until("both wait", |desk| desk.waiting() == 2).await;
    session.finish_turn(TurnReason::Completed);
    session.answers("mode Auto", Ok(()));
    desk.asks("!make").await;

    let began = Instant::now();
    for letter in "typing".chars() {
        let frames = desk.shared.drawn().len();
        desk.writes(&letter.to_string());
        note(&session);
        tokio::time::sleep(Duration::from_millis(160)).await;
        assert!(desk.shared.drawn().len() > frames, "{:?}", began.elapsed());
        assert_eq!(desk.waiting(), 1, "over after {:?}", began.elapsed());
    }
    assert_eq!(desk.shared.app().input.text(), "typing");

    // Nothing says that it went well, so nothing goes after it.
    settled().await;
    assert_eq!(took(&session), ["go", "!make"]);
    assert_eq!(desk.waiting(), 0);
    desk.draft_is("then this\ntyping").await;
    assert_eq!(desk.notices(), [unsent("!make did not report success")]);
}

const ASKED: &str = "Still running: 1 turn";

/// The session can still be at work when nothing on screen says so, and it is given a
/// moment to come to rest before the person is asked. They go on typing in that moment.
#[tokio::test(start_paused = true)]
async fn asking_to_leave_is_decided_without_holding_the_loop() {
    let desk = resting().await;
    let session = Arc::clone(desk.host.session());
    session.turn.send_replace(true);
    desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
    desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
    let began = Instant::now();
    desk.is_live("half").await;
    let took_ms = began.elapsed();
    assert!(took_ms < Duration::from_millis(100), "{took_ms:?}");
    assert!(!desk.screen().contains(ASKED), "{}", desk.screen());

    desk.shows(ASKED).await;
    let took_ms = began.elapsed();
    assert!(took_ms >= Duration::from_millis(250), "{took_ms:?}");
    assert!(took_ms < Duration::from_millis(350), "{took_ms:?}");
    assert_eq!(desk.shared.app().input.text(), "half");
}

#[tokio::test(start_paused = true)]
async fn a_session_that_comes_to_rest_in_time_is_left_without_a_question() {
    let desk = resting().await;
    let session = Arc::clone(desk.host.session());
    session.turn.send_replace(true);
    desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
    desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!desk.shared.gone());
    session.turn.send_replace(false);
    desk.until("gone", |desk| desk.shared.gone()).await;
    assert_eq!(desk.ends().await, Ok(0));
}

/// A person who asked to leave has nothing more to send, unless they stay after all, and
/// then it is theirs to send.
#[tokio::test(start_paused = true)]
async fn a_line_sent_after_asking_to_leave_comes_back_with_the_question() {
    let desk = resting().await;
    let session = Arc::clone(desk.host.session());
    session.turn.send_replace(true);
    desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
    desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
    desk.sends("one more thing");
    desk.shows(ASKED).await;
    assert_eq!(desk.shared.app().input.text(), "one more thing");
    assert_eq!(desk.waiting(), 0);
    assert_eq!(desk.notices(), [unsent("you asked to quit")]);
    settled().await;
    assert!(took(&session).is_empty(), "{:?}", took(&session));
}

/// Nobody is there to answer once the process is told to end.
#[tokio::test(start_paused = true)]
async fn a_signal_leaves_at_once_whatever_the_session_is_doing() {
    let desk = resting().await;
    desk.host.session().turn.send_replace(true);
    desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
    desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
    tokio::time::sleep(Duration::from_millis(50)).await;
    let began = Instant::now();
    desk.signals.raise();
    desk.until("gone", |desk| desk.shared.gone()).await;
    let took = began.elapsed();
    assert!(took < Duration::from_millis(50), "{took:?}");
}

/// A command that is still being started is work too, though nothing on screen says so.
#[tokio::test(start_paused = true)]
async fn leaving_while_a_command_is_starting_asks_about_it() {
    let desk = resting().await;
    let session = Arc::clone(desk.host.session());
    session.sits_on("!make");
    desk.sends("!make");
    desk.asks("!make").await;
    desk.sends("/quit");
    desk.shows("Still running: 1 command").await;
    settled().await;
    assert!(!desk.shared.gone());

    // Nothing is left to ask about once it could not start.
    session.answers("!make", Err(Error::Other("there is no shell".to_owned())));
    desk.until("gone", |desk| desk.shared.gone()).await;
}

impl Desk {
    /// Have the next session that is closed take until the test says what it comes to.
    fn closes_slowly(&self) -> Arc<Step<servo_agent_plugin_sdk::Result<()>>> {
        let closes = Arc::new(Step::default());
        *self.host.closes.lock().expect("not poisoned") = Some(Arc::clone(&closes));
        closes
    }
}

const CLOSING: &str = "Closing the previous session";

/// A session's own hooks run as it closes, and the one that took its place is not made to
/// wait for them. Leaving is: nothing else will close what is still open.
#[tokio::test(start_paused = true)]
async fn closing_the_previous_session_outlives_the_switch_but_not_the_surface() {
    let desk = resting().await;
    let closes = desk.closes_slowly();
    let next = desk.is_put_away().await;
    desk.is_live("start over").await;
    desk.shows(CLOSING).await;
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
    desk.until("sent", |_| took(&next) == ["start over"]).await;
    desk.shows("Working").await;
    assert!(!desk.screen().contains(CLOSING), "{}", desk.screen());
    next.finish_turn(TurnReason::Completed);
    desk.shows(CLOSING).await;

    desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
    desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
    desk.until("gone", |desk| desk.shared.gone()).await;
    settled().await;
    assert!(!desk.running.is_finished(), "one is still being closed");
    let host = Arc::clone(&desk.host);
    assert_eq!(host.closed(), [EndReason::Completed, EndReason::Completed]);
    closes.comes_to(Ok(()));
    assert_eq!(desk.ends().await, Ok(0));
    assert_eq!(host.closed().len(), 2, "each is closed once");
}

#[tokio::test(start_paused = true)]
async fn a_previous_session_that_cannot_be_closed_is_said_in_the_next() {
    let desk = resting().await;
    let closes = desk.closes_slowly();
    desk.is_put_away().await;
    desk.shows(CLOSING).await;
    closes.comes_to(Err(Error::Other("the disk is full".to_owned())));
    desk.shows("the previous session could not be closed: the disk is full")
        .await;
    desk.until("said", |desk| !desk.screen().contains(CLOSING))
        .await;
}

/// The person has their shell back when they ask to leave, however long the session takes
/// to close, and the exit says how it went.
#[tokio::test(start_paused = true)]
async fn leaving_restores_the_terminal_before_the_session_is_closed() {
    for (came, code) in [
        (Ok(()), 0),
        (Err(Error::Other("the disk is full".to_owned())), 1),
    ] {
        let desk = resting().await;
        let closes = desk.closes_slowly();
        desk.sends("/quit");
        desk.until("gone", |desk| desk.shared.gone()).await;
        settled().await;
        assert!(!desk.running.is_finished(), "it is still being closed");
        closes.comes_to(came);
        assert_eq!(desk.ends().await, Ok(code));
    }
}

/// A command can want what the session put away still holds, its log for one, so it waits
/// for the close. The one that leaves does not, and neither does a signal.
#[tokio::test(start_paused = true)]
async fn a_command_waits_for_the_previous_session_to_be_closed() {
    let desk = resting().await;
    let closes = desk.closes_slowly();
    desk.is_put_away().await;
    let after = FakeTree::of([]);
    *desk.host.other.lock().expect("not poisoned") = Some(Arc::clone(&after));
    desk.host.open.comes_to(Ok(()));
    desk.sends("/new");
    desk.shows(CLOSING).await;
    settled().await;
    assert_eq!(desk.host.closed().len(), 1, "it has not moved on");

    closes.comes_to(Ok(()));
    desk.until("moved on", |desk| desk.host.closed().len() == 2)
        .await;
    desk.sends("hello");
    desk.until("sent", |_| took(&after) == ["hello"]).await;

    for by_signal in [false, true] {
        let desk = resting().await;
        let closes = desk.closes_slowly();
        desk.is_put_away().await;
        if by_signal {
            desk.sends("/new");
            desk.shows(CLOSING).await;
            desk.signals.raise();
        } else {
            desk.sends("/quit");
        }
        desk.until("gone", |desk| desk.shared.gone()).await;
        settled().await;
        assert!(!desk.running.is_finished(), "one is still being closed");
        closes.comes_to(Ok(()));
        assert_eq!(desk.ends().await, Ok(if by_signal { 3 } else { 0 }));
    }
}

/// A session put away that did not close is said on the way out, and the exit is still
/// how the one that was left went.
#[tokio::test(start_paused = true)]
async fn a_previous_session_that_cannot_be_closed_does_not_change_the_exit() {
    let desk = resting().await;
    let closes = desk.closes_slowly();
    desk.is_put_away().await;
    desk.sends("/quit");
    desk.until("gone", |desk| desk.shared.gone()).await;
    closes.comes_to(Err(Error::Other("the disk is full".to_owned())));
    assert_eq!(desk.ends().await, Ok(0));
}

/// `auto` needs a model to review commands. Without one the key goes on to the mode
/// after it, and says why.
#[tokio::test(start_paused = true)]
async fn the_mode_key_passes_over_auto_when_it_cannot_start() {
    let desk = working().await;
    let session = Arc::clone(desk.host.session());
    session.sits_on("mode Auto");
    desk.press(KeyCode::Char('p'), KeyModifiers::CONTROL);
    desk.asks("mode Auto").await;
    let why = "$TYPESAFE_API_KEY is not set".to_owned();
    session.answers("mode Auto", Err(Error::Invalid(why)));
    desk.asks("mode Manual").await;
    settled().await;
    assert_eq!(desk.shared.app().mode, PermissionMode::Manual);
    desk.shows("auto was skipped: $TYPESAFE_API_KEY is not set")
        .await;
}
