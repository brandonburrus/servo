use servo_agent_plugin_sdk::{
    ApprovalBy, ApprovalDecision, ApprovalId, AskingAgent, AskingShell, AskingView, CallId,
    Capabilities, CommittedPayload, Denial, Escalation, Event, PermissionAccess, PermissionAnswer,
    PermissionCause, PermissionDecision, PermissionId, PermissionItem, PermissionMode,
    PermissionPattern, PermissionReport, PermissionVerdict, ProjectMode, QuestionId, Row, RowEntry,
    RowTemplate, StreamItem, ToolCallDelta, TransientPayload, TurnId, TurnReason,
};

use crate::app::permission::Stage;
use crate::app::{Action, App, Block, SETTLE, WHEEL};
use crate::held::Ahead;
use crate::history::History;
use crate::leaving::{Going, Leaving};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use servo_agent_plugin_sdk::TranscriptVerbosity;

pub(crate) fn app() -> App {
    let mut app = App::new("a/model".to_owned(), History::at(None));
    app.transcript = TranscriptVerbosity::Full;
    app
}

pub(crate) fn event(payload: CommittedPayload) -> StreamItem {
    StreamItem::Event {
        event: Box::new(Event::committed(1, "2026-01-01T00:00:00.000Z", payload)),
        queued_at_unix_us: None,
    }
}

pub(crate) fn press(app: &mut App, code: KeyCode) -> Action {
    app.key(KeyEvent::new(code, KeyModifiers::NONE))
}

/// The screen, drawn as the loop draws it, with nothing left for the reader to read
/// after: a key pressed from here on was typed at what it shows.
pub(crate) fn drawn(app: &mut App, width: u16, height: u16) -> String {
    let screen = shown(app, width, height);
    app.caught_up();
    screen
}

/// The screen, drawn while keys may still be waiting to be read: what the draw
/// measured goes back to the app.
fn shown(app: &mut App, width: u16, height: u16) -> String {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
    let mut settled = crate::view::Settled::default();
    app.bring_agents_forward();
    terminal
        .draw(|frame| {
            settled = crate::view::draw(frame, &crate::view::View::from(&*app));
        })
        .expect("draw");
    app.settle(settled);
    let buffer = terminal.backend().buffer();
    let rows: Vec<String> = (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect();
    rows.join("\n")
}

pub(crate) fn manual() -> PermissionCause {
    PermissionCause::mode(PermissionMode::Manual, None)
}

/// A command item, offering `suggested`.
pub(crate) fn command(line: &str, suggested: &str, cause: PermissionCause) -> PermissionItem {
    PermissionItem::command(
        line.split(' ').map(|word| Some(word.to_owned())).collect(),
        PermissionVerdict::Ask,
        cause,
    )
    .suggesting(suggested)
}

/// A question about a call of the running turn.
pub(crate) struct Asking {
    pub(crate) id: &'static str,
    pub(crate) call_id: Option<&'static str>,
    pub(crate) line: String,
    pub(crate) items: Vec<PermissionItem>,
    pub(crate) unreadable: Option<&'static str>,
    pub(crate) rerun: bool,
    pub(crate) agent: Option<AskingAgent>,
    pub(crate) shell: Option<AskingShell>,
    pub(crate) view: Option<AskingView>,
}

impl Asking {
    pub(crate) fn about(line: &str, items: Vec<PermissionItem>) -> Self {
        Self {
            id: "perm_1",
            call_id: Some("call_1"),
            line: line.to_owned(),
            items,
            unreadable: None,
            rerun: false,
            agent: None,
            shell: None,
            view: None,
        }
    }

    /// `line`, which agent `agent` asks about as `id`.
    pub(crate) fn by_agent(id: &'static str, agent: &str, line: &str) -> Self {
        Self {
            id,
            call_id: None,
            agent: Some(AskingAgent::new(agent, "tidy the notes").in_dir("/work/notes")),
            ..Self::about(line, vec![command(line, line, manual()).at(0, line.len())])
        }
    }

    /// `git push origin main`, which the mode asks about.
    pub(crate) fn push() -> Self {
        Self::about(
            "git push origin main",
            vec![command("git push origin main", "git push", manual()).at(0, 20)],
        )
    }

    pub(crate) fn event(self) -> StreamItem {
        event(CommittedPayload::PermissionRequested {
            permission_id: self.id.into(),
            call_id: self.call_id.map(CallId::from),
            line: self.line,
            items: self.items,
            unreadable: self.unreadable.map(str::to_owned),
            rerun: self.rerun,
            agent: self.agent,
            shell: self.shell,
            view: self.view,
        })
    }
}

/// An app with `asking` on screen, read to its end and standing long enough
/// that `Enter` answers it.
pub(crate) fn standing(asking: Asking) -> App {
    let mut app = app();
    app.apply(asking.event());
    drawn(&mut app, 80, 24);
    settle(&mut app);
    app
}

pub(crate) fn settle(app: &mut App) {
    app.permissions.front_mut().expect("a box").standing.stand();
}

fn resolve(id: &str, answer: PermissionAnswer) -> Action {
    Action::ResolvePermission(PermissionId::from(id), answer)
}

fn resolved(id: &str, answer: PermissionDecision) -> StreamItem {
    event(CommittedPayload::PermissionResolved {
        keyed: Vec::new(),
        permission_id: id.into(),
        answer,
        by: ApprovalBy::User,
        reason: None,
    })
}

pub(crate) fn type_in(app: &mut App, text: &str) {
    for character in text.chars() {
        assert_eq!(press(app, KeyCode::Char(character)), Action::None);
    }
}

/// Take the answer `down` places below `No`.
pub(crate) fn choose(app: &mut App, down: usize) -> Action {
    for _ in 0..down {
        press(app, KeyCode::Down);
    }
    press(app, KeyCode::Enter)
}

#[test]
fn no_is_selected_first_and_once_is_the_answer_below_it() {
    let mut app = standing(Asking::push());
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        resolve("perm_1", PermissionAnswer::deny(None))
    );
    assert!(app.permissions.is_empty());

    let mut app = standing(Asking::push());
    assert_eq!(
        choose(&mut app, 1),
        resolve("perm_1", PermissionAnswer::Once)
    );
}

#[test]
fn escape_refuses_at_once() {
    let mut app = app();
    app.apply(Asking::push().event());
    assert_eq!(
        press(&mut app, KeyCode::Esc),
        resolve("perm_1", PermissionAnswer::deny(None)),
        "refusing needs no care"
    );
}

#[test]
fn a_key_meant_for_the_prompt_cannot_approve() {
    let mut app = app();
    app.input.insert("half a prom");
    app.apply(Asking::push().event());
    drawn(&mut app, 80, 24);
    press(&mut app, KeyCode::Down);
    assert_eq!(press(&mut app, KeyCode::Enter), Action::None);
    type_in(&mut app, "pt");
    app.paste("pasted");
    assert_eq!(app.permissions.len(), 1, "still waiting");

    settle(&mut app);
    for modifiers in [
        KeyModifiers::SHIFT,
        KeyModifiers::CONTROL,
        KeyModifiers::ALT,
    ] {
        assert_eq!(
            app.key(KeyEvent::new(KeyCode::Enter, modifiers)),
            Action::None,
            "{modifiers:?} is the field's"
        );
    }
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        resolve("perm_1", PermissionAnswer::Once)
    );
    assert_eq!(app.input.text(), "half a prom", "what was typed is kept");
}

#[test]
fn a_reason_goes_to_the_model_with_the_refusal() {
    let mut app = standing(Asking::push());
    press(&mut app, KeyCode::Tab);
    type_in(&mut app, "use the fork");
    app.paste(" at\r\nupstream\u{202e}");
    assert_eq!(
        app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)),
        Action::None,
        "a reason is one line"
    );
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        resolve(
            "perm_1",
            PermissionAnswer::deny(Some("use the fork at upstream".to_owned()))
        )
    );
}

#[test]
fn an_empty_reason_is_none_and_the_typed_one_survives_a_look_at_the_answers() {
    let mut app = standing(Asking::push());
    press(&mut app, KeyCode::Tab);
    type_in(&mut app, "  ");
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        resolve("perm_1", PermissionAnswer::deny(None))
    );

    let mut app = standing(Asking::push());
    press(&mut app, KeyCode::Tab);
    type_in(&mut app, "later");
    press(&mut app, KeyCode::Tab);
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        resolve("perm_1", PermissionAnswer::deny(Some("later".to_owned())))
    );
}

fn answers(app: &App) -> Vec<PermissionDecision> {
    app.permissions.front().expect("a box").answers.clone()
}

/// What a glob cannot settle is not offered: a line nobody could read, a part no
/// glob describes, an `ask` entry that would win over an `allow`, and a file.
#[test]
fn an_answer_that_could_not_hold_is_left_out() {
    use PermissionDecision::{Always, Deny, Once, Session};

    assert_eq!(
        answers(&standing(Asking::push())),
        [Deny, Once, Session, Always]
    );

    let unreadable = Asking {
        unreadable: Some("eval of a variable"),
        ..Asking::about("eval $X", Vec::new())
    };
    assert_eq!(answers(&standing(unreadable)), [Deny, Once]);

    let mut unnamed = command("$X push", "", manual());
    unnamed.suggested = None;
    let mixed = Asking::about(
        "git push; $X push",
        vec![command("git push", "git push", manual()), unnamed],
    );
    assert_eq!(answers(&standing(mixed)), [Deny, Once]);

    let entry = PermissionCause::entry("git push", Some("/home/me/config.json".to_owned()));
    let by_entry = Asking::about(
        "npm i && git push",
        vec![
            command("npm i", "npm i", manual()),
            command("git push", "git push", entry.clone()),
        ],
    );
    assert_eq!(answers(&standing(by_entry)), [Deny, Once, Session]);

    let file = PermissionItem::file(
        "/work/a.sql",
        PermissionAccess::Write,
        PermissionVerdict::Ask,
        entry,
    )
    .suggesting("/work/a.sql");
    let guarded = Asking::about("rm a.sql", vec![file]);
    assert_eq!(answers(&standing(guarded)), [Deny, Once, Session]);
}

/// The answers that run it wait until the whole line has been on screen, however
/// the keys are pressed.
#[test]
fn a_long_line_is_read_to_its_end_before_it_can_be_allowed() {
    let line = (0..60)
        .map(|n| format!("echo {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut app = app();
    app.apply(Asking::about(&line, vec![command("echo 59", "echo", manual())]).event());
    let first = drawn(&mut app, 80, 24);
    assert!(first.contains("Command: echo 0"), "{first}");
    assert!(first.contains("Read the whole command"), "{first}");
    assert!(!first.contains("Once"), "{first}");
    settle(&mut app);
    press(&mut app, KeyCode::Down);
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        resolve("perm_1", PermissionAnswer::deny(None)),
        "only No is there to take"
    );

    let mut app = self::app();
    app.apply(Asking::about(&line, vec![command("echo 59", "echo", manual())]).event());
    drawn(&mut app, 80, 24);
    for _ in 0..12 {
        press(&mut app, KeyCode::PageDown);
        drawn(&mut app, 80, 24);
    }
    let last = drawn(&mut app, 80, 24);
    assert!(last.contains("echo 59"), "{last}");
    settle(&mut app);
    assert_eq!(
        choose(&mut app, 1),
        resolve("perm_1", PermissionAnswer::Once)
    );
}

fn turn_started(id: &str) -> StreamItem {
    event(CommittedPayload::TurnStarted {
        turn_id: TurnId::from(id),
    })
}

fn turn_finished(id: &str) -> StreamItem {
    event(CommittedPayload::TurnFinished {
        turn_id: TurnId::from(id),
        reason: TurnReason::Interrupted,
        stopped_by: None,
    })
}

fn ctrl_c(app: &mut App) -> Action {
    app.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))
}

/// Interrupting stops the turn, and the session refuses the question with it.
/// With nothing running there is only the question to stop, and the prompt in the
/// field is not what it throws away.
#[test]
fn ctrl_c_interrupts_a_turn_and_refuses_when_none_is_running() {
    let mut app = app();
    app.apply(turn_started("turn_1"));
    app.apply(Asking::push().event());
    assert_eq!(ctrl_c(&mut app), Action::Interrupt);
    assert_eq!(
        app.permissions.len(),
        1,
        "the session's own answer closes it"
    );
    app.apply(resolved("perm_1", PermissionDecision::Deny));
    assert!(app.permissions.is_empty());

    let mut idle = self::app();
    idle.input.insert("draft");
    idle.apply(
        Asking {
            call_id: None,
            ..Asking::push()
        }
        .event(),
    );
    assert_eq!(
        ctrl_c(&mut idle),
        resolve("perm_1", PermissionAnswer::deny(None))
    );
    assert_eq!(idle.input.text(), "draft");
    assert!(!idle.quit);
}

#[test]
fn questions_wait_their_turn_oldest_first_and_each_must_settle() {
    let mut app = standing(Asking::push());
    for id in ["perm_2", "perm_3"] {
        app.apply(
            Asking {
                id,
                ..Asking::push()
            }
            .event(),
        );
    }
    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("1 of 3"), "{screen}");
    assert_eq!(
        choose(&mut app, 1),
        resolve("perm_1", PermissionAnswer::Once)
    );

    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("1 of 2"), "{screen}");
    press(&mut app, KeyCode::Down);
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        Action::None,
        "a second press of the key that answered the last one answers nothing"
    );
    settle(&mut app);
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        resolve("perm_2", PermissionAnswer::Once)
    );
    let screen = drawn(&mut app, 80, 24);
    assert!(!screen.contains("1 of"), "one waits alone: {screen}");
}

#[test]
fn a_question_resolved_elsewhere_leaves_the_queue() {
    let mut app = standing(Asking::push());
    app.apply(
        Asking {
            id: "perm_2",
            ..Asking::push()
        }
        .event(),
    );
    app.apply(
        Asking {
            id: "perm_3",
            ..Asking::push()
        }
        .event(),
    );

    app.apply(resolved("perm_2", PermissionDecision::Once));
    assert_eq!(app.permissions.len(), 2);
    app.apply(resolved("perm_1", PermissionDecision::Deny));
    assert_eq!(app.permissions.len(), 1);
    drawn(&mut app, 80, 24);
    press(&mut app, KeyCode::Down);
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        Action::None,
        "the one that came forward has not stood yet"
    );
    app.apply(resolved("other", PermissionDecision::Deny));
    assert_eq!(app.permissions.len(), 1);
}

/// A job asks while no turn runs, or while one does: its question is not the
/// turn's to take away.
#[test]
fn a_jobs_question_outlives_the_turn_and_a_calls_does_not() {
    for end in [
        (|app: &mut App| {
            app.apply(turn_finished("turn_1"));
        }) as fn(&mut App),
        App::unreported,
    ] {
        let mut app = app();
        app.apply(turn_started("turn_1"));
        app.apply(Asking::push().event());
        app.apply(
            Asking {
                id: "perm_job",
                call_id: None,
                ..Asking::push()
            }
            .event(),
        );
        end(&mut app);
        assert_eq!(app.permissions.len(), 1);
        assert_eq!(
            press(&mut app, KeyCode::Esc),
            resolve("perm_job", PermissionAnswer::deny(None))
        );
    }
}

/// The end of a turn that is no longer the running one says nothing about the
/// calls of the one that is.
#[test]
fn an_older_turns_end_leaves_the_running_turns_question() {
    let mut app = app();
    app.apply(turn_started("turn_1"));
    app.apply(turn_started("turn_2"));
    app.apply(Asking::push().event());
    app.apply(turn_finished("turn_1"));
    assert_eq!(app.permissions.len(), 1);
}

/// A sandbox approval stands in front of a permission question, and that in front
/// of an owner question. Each comes back as it was left.
#[test]
fn an_approval_comes_first_then_a_permission_then_an_owner_question() {
    let mut app = app();
    app.apply(event(CommittedPayload::QuestionRequested {
        question_id: QuestionId::from("q_1"),
        call_id: "call_q".into(),
        question: "Which name?".to_owned(),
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
    }));
    drawn(&mut app, 80, 24);
    type_in(&mut app, "servo");
    app.apply(Asking::push().event());
    drawn(&mut app, 80, 24);
    settle(&mut app);
    press(&mut app, KeyCode::Tab);
    type_in(&mut app, "wait");
    app.apply(refused_by_the_sandbox(false, None));

    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("The sandbox refused"), "{screen}");
    assert!(!screen.contains("Command:"), "{screen}");
    assert!(!screen.contains("Which name?"), "{screen}");
    assert_eq!(
        press(&mut app, KeyCode::Esc),
        Action::Resolve(ApprovalId::from("apr_1"), ApprovalDecision::Deny)
    );

    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("wait"), "{screen}");
    assert!(!screen.contains("Which name?"), "{screen}");
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        Action::None,
        "coming back into view, it has to stand again"
    );
    settle(&mut app);
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        resolve("perm_1", PermissionAnswer::deny(Some("wait".to_owned())))
    );
    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("Which name?"), "{screen}");
    assert!(screen.contains("servo"), "{screen}");
}

/// The end of a turn takes its approval down, and a job's question behind it comes
/// forward then, however long it has waited.
#[test]
fn a_question_uncovered_by_the_end_of_a_turn_has_to_stand() {
    for end in [
        (|app: &mut App| {
            app.apply(turn_finished("turn_1"));
        }) as fn(&mut App),
        App::unreported,
    ] {
        let mut app = standing(Asking {
            call_id: None,
            ..Asking::push()
        });
        app.apply(turn_started("turn_1"));
        app.apply(refused_by_the_sandbox(false, None));
        end(&mut app);
        assert!(app.approval.is_none());
        assert_eq!(press(&mut app, KeyCode::Enter), Action::None);
        settle(&mut app);
        assert_eq!(
            press(&mut app, KeyCode::Enter),
            resolve("perm_1", PermissionAnswer::deny(None))
        );
    }
}

fn asked_to_leave(app: &mut App) {
    app.leaving = Some(Leaving::new(Going {
        turns: 1,
        ..Going::default()
    }));
}

/// A person who asked to leave answers that first, with the questions still waiting
/// behind it, and the `Enter` that kept the session does not answer one of them.
#[test]
fn the_question_about_leaving_comes_before_a_permission_question() {
    let mut app = app();
    asked_to_leave(&mut app);
    app.apply(Asking::push().event());
    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("Still running: 1 turn"), "{screen}");
    assert!(!screen.contains("Command:"), "{screen}");
    app.paste("words");
    settle(&mut app);

    press(&mut app, KeyCode::Down);
    assert_eq!(press(&mut app, KeyCode::Enter), Action::None);
    assert!(app.leaving.is_none() && !app.quit, "the second row cancels");
    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("Command: git push"), "{screen}");
    assert_eq!(press(&mut app, KeyCode::Enter), Action::None);
    settle(&mut app);
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        resolve("perm_1", PermissionAnswer::deny(None))
    );
}

/// The `Enter` that closes an approval must not go on to end the session behind it,
/// whichever way the approval closed.
#[test]
fn the_question_about_leaving_has_to_stand_once_an_approval_is_gone() {
    for close in [
        (|app: &mut App| {
            press(app, KeyCode::Esc);
        }) as fn(&mut App),
        |app| {
            app.apply(turn_finished("turn_1"));
        },
        App::unreported,
    ] {
        let mut app = app();
        app.apply(turn_started("turn_1"));
        asked_to_leave(&mut app);
        app.leaving.as_mut().expect("the question").stand();
        app.apply(refused_by_the_sandbox(false, None));
        close(&mut app);
        assert!(app.approval.is_none());
        drawn(&mut app, 80, 24);
        press(&mut app, KeyCode::Enter);
        assert!(!app.quit && app.leaving.is_some());
        app.leaving.as_mut().expect("the question").stand();
        press(&mut app, KeyCode::Enter);
        assert!(app.quit);
    }
}

/// The `/agents` screen gives its place to a question, with its keys and the wheel,
/// and has it back after the answer.
#[test]
fn a_question_goes_over_the_agents_screen() {
    let mut app = app();
    app.agents = Some(crate::agents::Screen::new(&app, Vec::new()));
    let before = drawn(&mut app, 80, 24);
    assert!(before.contains("Esc Close"), "{before}");
    app.apply(Asking::push().event());
    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("Command: git push"), "{screen}");
    assert!(!screen.contains("Esc Close"), "{screen}");
    assert_eq!(
        press(&mut app, KeyCode::Esc),
        resolve("perm_1", PermissionAnswer::deny(None))
    );
    assert!(app.agents.is_some());
    assert_eq!(drawn(&mut app, 80, 24), before);
}

/// The wheel over the box reads a line too long for it and never moves the answer.
/// Above the box, and over one with nothing more to read, it is the transcript's.
#[test]
fn the_wheel_reads_the_box_and_never_moves_its_answer() {
    let wheel = |app: &mut App, row: u16| {
        app.wheel(&MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 0,
            row,
            modifiers: KeyModifiers::NONE,
        })
    };
    let line = (0..60)
        .map(|n| format!("echo {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut app = app();
    app.apply(Asking::about(&line, vec![command("echo 59", "echo", manual())]).event());
    let first = drawn(&mut app, 80, 24);
    let scroll = |app: &App| app.permissions.front().expect("a box").read().scroll;
    assert!(!wheel(&mut app, 0), "an empty transcript has nowhere to go");
    assert_eq!(scroll(&app), 0);
    assert!(wheel(&mut app, 20));
    assert_eq!(scroll(&app), WHEEL);
    assert_ne!(drawn(&mut app, 80, 24), first);
    for _ in 0..60 {
        wheel(&mut app, 20);
        drawn(&mut app, 80, 24);
    }
    assert!(!wheel(&mut app, 20), "held at the end, not passed on");
    let ask = app.permissions.front().expect("a box");
    assert!(ask.read().whole, "reading it by the wheel is reading it");
    assert_eq!(ask.pick, 0);

    let mut app = standing(Asking::push());
    wheel(&mut app, 20);
    assert_eq!(app.permissions.front().expect("a box").pick, 0);
}

/// The pop-up that stops background jobs would take the `Enter` that answered the
/// box in front of it.
#[test]
fn a_question_from_a_job_closes_the_force_stop_pop_up() {
    let mut app = app();
    app.set_background_jobs(1);
    press(&mut app, KeyCode::Esc);
    drawn(&mut app, 80, 24);
    assert!(app.force_stop);
    app.read_the_box();
    app.apply(
        Asking {
            call_id: None,
            ..Asking::push()
        }
        .event(),
    );
    let screen = drawn(&mut app, 80, 24);
    assert!(!screen.contains("Stop background jobs?"), "{screen}");
    settle(&mut app);
    choose(&mut app, 1);
    drawn(&mut app, 80, 24);
    assert_eq!(press(&mut app, KeyCode::Enter), Action::None);
}

/// The transcript can be read while the box is up, by the keys that always move it.
#[test]
fn the_transcript_scrolls_behind_the_box() {
    let mut app = app();
    for n in 0..60 {
        app.said(&format!("line {n}"));
    }
    app.apply(Asking::push().event());
    drawn(&mut app, 80, 24);
    assert!(app.follow);
    assert_eq!(
        app.key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT)),
        Action::None
    );
    assert!(!app.follow, "shift+up reads back");
    drawn(&mut app, 80, 24);
    press(&mut app, KeyCode::PageUp);
    assert_eq!(app.permissions.len(), 1);
}

/// A log asks nothing: what the session still waits for is asked apart from it.
#[test]
fn a_replay_asks_nothing() {
    let mut app = app();
    app.replay(
        [
            Asking::push().event(),
            resolved("perm_1", PermissionDecision::Once),
        ],
        &[],
    );
    assert!(app.permissions.is_empty());

    app.replay([Asking::push().event()], &[]);
    assert!(app.permissions.is_empty());
    // Its line is known all the same, for when the answer comes.
    app.apply(resolved("perm_1", PermissionDecision::Once));
    assert_eq!(notes(&app).len(), 2);
}

fn commands(patterns: &[&str]) -> Vec<PermissionPattern> {
    patterns
        .iter()
        .map(|pattern| PermissionPattern::command(*pattern))
        .collect()
}

/// Take the answer `down` places below `No`, which asks what to remember, and let
/// that stand.
pub(crate) fn remembering(app: &mut App, down: usize) -> String {
    assert_eq!(choose(app, down), Action::None, "it asks for a glob first");
    settle(app);
    drawn(app, 80, 24)
}

#[test]
fn this_session_asks_for_a_glob_that_starts_as_the_suggestion() {
    let mut app = standing(Asking::push());
    assert_eq!(choose(&mut app, 2), Action::None);
    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("Allow for this session"), "{screen}");
    assert!(screen.contains("│ git push "), "{screen}");
    assert!(screen.contains("covers git push origin main"), "{screen}");
    assert!(!screen.contains("permissions.commands"), "{screen}");
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        Action::None,
        "a double press does not accept a glob nobody has read"
    );
    settle(&mut app);
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        resolve("perm_1", PermissionAnswer::Session(commands(&["git push"])))
    );
}

/// "Always" shows the entry as it would be written, and it follows the edit.
#[test]
fn always_shows_the_entry_it_writes() {
    let mut app = standing(Asking::push());
    let screen = remembering(&mut app, 3);
    assert!(screen.contains("Always allow"), "{screen}");
    assert!(
        screen.contains("adds \"git push\": \"allow\" to permissions.commands"),
        "{screen}"
    );
    type_in(&mut app, "  origin");
    let screen = drawn(&mut app, 80, 24);
    assert!(
        screen.contains("adds \"git push origin\": \"allow\" to permissions.commands"),
        "single spaces, as it is matched: {screen}"
    );
    assert!(screen.contains("covers git push origin main"), "{screen}");
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        resolve(
            "perm_1",
            PermissionAnswer::Always(commands(&["git push origin"]))
        )
    );
}

#[test]
fn an_edited_glob_that_stops_covering_the_command_says_so() {
    let mut app = standing(Asking::push());
    remembering(&mut app, 2);
    type_in(&mut app, "y");
    let screen = drawn(&mut app, 80, 24);
    assert!(
        screen.contains("does not cover git push origin main"),
        "{screen}"
    );
    press(&mut app, KeyCode::Backspace);
    press(&mut app, KeyCode::Home);
    press(&mut app, KeyCode::Delete);
    app.paste("*\n");
    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("│ * it push"), "{screen}");
    assert!(screen.contains("does not cover"), "{screen}");
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        resolve(
            "perm_1",
            PermissionAnswer::Session(commands(&["* it push"]))
        ),
        "the owner may still mean it: the line runs, and the next one asks"
    );
}

#[test]
fn an_invalid_glob_cannot_be_accepted() {
    let mut app = standing(Asking::push());
    remembering(&mut app, 3);
    for _ in 0.."git push".len() {
        press(&mut app, KeyCode::Backspace);
    }
    let screen = drawn(&mut app, 80, 24);
    assert!(
        screen.contains("a command glob cannot be empty"),
        "{screen}"
    );
    assert!(!screen.contains("permissions.commands"), "{screen}");
    assert_eq!(press(&mut app, KeyCode::Enter), Action::None);
    assert_eq!(app.permissions.len(), 1);
    type_in(&mut app, "git");
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        resolve("perm_1", PermissionAnswer::Always(commands(&["git"])))
    );
}

pub(crate) fn three_parts() -> Asking {
    Asking::about(
        "npm ci && git push a && git push b",
        vec![
            command("npm ci", "npm ci", manual()).at(0, 6),
            command("git push a", "git push", manual()).at(10, 20),
            command("git push b", "git push", manual()).at(24, 34),
        ],
    )
}

/// One glob for each thing asked about, and equal suggestions are one.
#[test]
fn a_line_with_several_questions_asks_for_a_glob_each() {
    let mut app = standing(three_parts());
    let screen = remembering(&mut app, 2);
    assert_eq!(screen.matches("covers").count(), 2, "{screen}");
    assert!(screen.contains("covers both commands"), "{screen}");

    press(&mut app, KeyCode::Down);
    type_in(&mut app, " a");
    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("does not cover git push b"), "{screen}");
    press(&mut app, KeyCode::Up);
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        Action::None,
        "Enter goes on to the next glob"
    );
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        resolve(
            "perm_1",
            PermissionAnswer::Session(commands(&["npm ci", "git push a"]))
        )
    );
}

#[test]
fn an_invalid_glob_anywhere_takes_the_keyboard() {
    let mut app = standing(three_parts());
    remembering(&mut app, 2);
    for _ in 0..6 {
        press(&mut app, KeyCode::Backspace);
    }
    press(&mut app, KeyCode::Down);
    assert_eq!(press(&mut app, KeyCode::Enter), Action::None);
    type_in(&mut app, "npm");
    press(&mut app, KeyCode::Enter);
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        resolve(
            "perm_1",
            PermissionAnswer::Session(commands(&["npm", "git push"]))
        )
    );
}

#[test]
fn two_globs_edited_into_one_are_remembered_once() {
    let mut app = standing(three_parts());
    remembering(&mut app, 2);
    for _ in 0..6 {
        press(&mut app, KeyCode::Backspace);
    }
    type_in(&mut app, "git push");
    press(&mut app, KeyCode::Enter);
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        resolve("perm_1", PermissionAnswer::Session(commands(&["git push"])))
    );
}

/// Tab goes back to the answers with the edit kept, and Esc refuses from anywhere.
#[test]
fn a_glob_can_be_left_for_the_answers_and_come_back_to() {
    let mut app = standing(Asking::push());
    remembering(&mut app, 2);
    type_in(&mut app, " origin");
    press(&mut app, KeyCode::Tab);
    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("│ This session"), "{screen}");
    press(&mut app, KeyCode::Enter);
    settle(&mut app);
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        resolve(
            "perm_1",
            PermissionAnswer::Session(commands(&["git push origin"]))
        )
    );

    let mut app = standing(Asking::push());
    remembering(&mut app, 2);
    assert_eq!(
        press(&mut app, KeyCode::Esc),
        resolve("perm_1", PermissionAnswer::deny(None))
    );
    let mut app = standing(Asking::push());
    remembering(&mut app, 2);
    assert_eq!(
        ctrl_c(&mut app),
        resolve("perm_1", PermissionAnswer::deny(None))
    );
}

pub(crate) fn guarded(path: &str, access: PermissionAccess) -> PermissionItem {
    PermissionItem::file(
        path,
        access,
        PermissionVerdict::Ask,
        PermissionCause::entry("migrations/**", Some("/work/.servo.json".to_owned())),
    )
    .suggesting(path)
}

/// A file's glob is the path, and what it covers is read against the checkout, as
/// the session reads it.
#[test]
fn a_file_is_remembered_by_its_path_and_how_it_is_used() {
    let checkout = tempfile::tempdir().expect("a directory");
    let root = checkout.path().canonicalize().expect("a real path");
    std::fs::create_dir_all(root.join(".git")).expect("a checkout");
    std::fs::create_dir_all(root.join("app")).expect("a folder in it");
    let path = root.join("migrations/1.sql").display().to_string();
    let file = |access| Asking::about("psql -f 1.sql", vec![guarded(&path, access)]);

    let mut app = app();
    app.workspace = root.join("app");
    app.apply(file(PermissionAccess::Read).event());
    drawn(&mut app, 200, 24);
    settle(&mut app);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    settle(&mut app);
    let screen = drawn(&mut app, 200, 24);
    assert!(
        screen.contains(&format!("covers reading {path}")),
        "{screen}"
    );
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        resolve(
            "perm_1",
            PermissionAnswer::Session(vec![PermissionPattern::file(
                path.clone(),
                PermissionAccess::Read
            )])
        )
    );

    for (glob, says) in [
        ("migrations/**", "covers writing"),
        ("app/**", "does not cover writing"),
        ("../x", "a file glob cannot hold .."),
    ] {
        let mut app = self::app();
        app.workspace = root.join("app");
        app.apply(file(PermissionAccess::Write).event());
        drawn(&mut app, 200, 24);
        settle(&mut app);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        drawn(&mut app, 200, 24);
        for _ in 0..path.chars().count() {
            press(&mut app, KeyCode::Backspace);
        }
        type_in(&mut app, glob);
        let screen = drawn(&mut app, 200, 24);
        assert!(screen.contains(says), "{glob}: {screen}");
    }
}

fn answered(id: &str, answer: PermissionDecision, by: ApprovalBy) -> StreamItem {
    event(CommittedPayload::PermissionResolved {
        keyed: Vec::new(),
        permission_id: id.into(),
        answer,
        by,
        reason: None,
    })
}

/// The one-line notes the transcript holds.
fn notes(app: &App) -> Vec<String> {
    app.blocks
        .iter()
        .filter_map(|block| match block {
            Block::Note { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn calls(app: &App) -> usize {
    app.blocks
        .iter()
        .filter(|block| matches!(block, Block::Tool(_)))
        .count()
}

fn writing(call_id: Option<&str>) -> StreamItem {
    StreamItem::Event {
        event: Box::new(Event::transient(TransientPayload::ModelDelta {
            req_id: "req_1".into(),
            block: None,
            reasoning: None,
            text: None,
            opaque: None,
            tool_call_delta: Some(ToolCallDelta::new(
                0,
                call_id.map(CallId::from),
                Some("bash".to_owned()),
                Some(r#"{"command":"git push origin main"}"#.to_owned()),
            )),
        })),
        queued_at_unix_us: None,
    }
}

/// The row a call was written on is the row it waits on and the row it runs on.
#[test]
fn a_waiting_call_keeps_one_row_from_being_written_to_running() {
    for id in [Some("call_1"), None] {
        let mut app = app();
        app.apply(writing(id));
        app.apply(Asking::push().event());
        assert_eq!(calls(&app), 1, "{id:?}");
        app.apply(answered(
            "perm_1",
            PermissionDecision::Once,
            ApprovalBy::User,
        ));
        app.apply(event(CommittedPayload::ToolStarted {
            call_id: "call_1".into(),
            description: "Publish".to_owned(),
            command: "git push origin main".to_owned(),
            timeout_s: 60,
            shell: None,
            allowed: None,
        }));
        assert_eq!(calls(&app), 1, "{id:?}");
    }
}

/// A command that is stopped at a guarded file is running already, and so is one
/// whose Servo command asks.
#[test]
fn a_question_about_a_running_call_adds_no_row() {
    let mut app = app();
    app.apply(event(CommittedPayload::ToolStarted {
        call_id: "call_1".into(),
        description: "Migrate".to_owned(),
        command: "./migrate.sh".to_owned(),
        timeout_s: 60,
        shell: None,
        allowed: None,
    }));
    app.apply(
        Asking {
            rerun: true,
            ..Asking::push()
        }
        .event(),
    );
    assert_eq!(calls(&app), 1);
}

#[test]
fn an_answer_leaves_a_line_that_says_what_was_allowed_and_by_whom() {
    use PermissionDecision::{Always, Deny, Once};
    let line = "git push origin main";
    for (answer, by, said) in [
        (Once, ApprovalBy::User, "You allowed this once"),
        (Once, ApprovalBy::Hook, "A hook allowed this once"),
        (Always, ApprovalBy::User, "You allowed this from now on"),
    ] {
        let mut app = app();
        app.apply(Asking::push().event());
        app.apply(answered("perm_1", answer, by));
        assert_eq!(notes(&app), [format!("{said}: {line}")]);
    }

    // The veto that follows says why a call did not run.
    let mut refused = app();
    refused.apply(Asking::push().event());
    refused.apply(answered("perm_1", Deny, ApprovalBy::User));
    assert!(notes(&refused).is_empty());
}

/// Nothing else says these were refused, so the answer does, with the reason it was
/// given: a job has no call to close, a call that ran keeps its own result, and so
/// does one that goes on after a Servo command inside it was refused.
#[test]
fn a_refusal_nothing_else_records_leaves_a_line() {
    let line = "git push origin main";
    let refused = |by, reason: Option<&str>| {
        event(CommittedPayload::PermissionResolved {
            keyed: Vec::new(),
            permission_id: "perm_1".into(),
            answer: PermissionDecision::Deny,
            by,
            reason: reason.map(str::to_owned),
        })
    };

    let mut job = app();
    job.apply(
        Asking {
            call_id: None,
            ..Asking::push()
        }
        .event(),
    );
    job.apply(refused(ApprovalBy::User, Some("use \u{1b}[31mthe fork")));
    assert_eq!(
        notes(&job),
        [format!("You refused this: {line} (use the fork)")]
    );

    let mut rerun = app();
    rerun.apply(running());
    rerun.apply(
        Asking {
            rerun: true,
            ..Asking::push()
        }
        .event(),
    );
    rerun.apply(refused(ApprovalBy::Hook, None));
    assert_eq!(
        notes(&rerun),
        [format!("A hook refused to run this again: {line}")]
    );

    let mut inside = app();
    inside.apply(running());
    inside.apply(Asking::push().event());
    inside.apply(refused(
        ApprovalBy::Policy,
        Some("servo ended before the user answered"),
    ));
    assert_eq!(
        notes(&inside),
        [format!(
            "Servo refused this: {line} (servo ended before the user answered)"
        )]
    );
}

/// The call `Asking` is about, already running.
fn running() -> StreamItem {
    event(CommittedPayload::ToolStarted {
        call_id: "call_1".into(),
        description: "Publish".to_owned(),
        command: "./publish.sh".to_owned(),
        timeout_s: 60,
        shell: None,
        allowed: None,
    })
}

/// What the session remembers is said as the glob it is, once it is in the log.
#[test]
fn an_answer_for_the_session_is_said_by_what_it_remembers() {
    let mut app = app();
    app.apply(Asking::push().event());
    app.apply(answered(
        "perm_1",
        PermissionDecision::Session,
        ApprovalBy::User,
    ));
    for pattern in [
        PermissionPattern::command("git push"),
        PermissionPattern::file("/work/\u{202e}a.sql", PermissionAccess::Write),
        PermissionPattern::file("/work/b.sql", PermissionAccess::Read),
    ] {
        app.apply(event(CommittedPayload::PermissionRemembered {
            kind: pattern.kind,
            pattern: pattern.pattern,
            access: pattern.access,
        }));
    }
    assert_eq!(
        notes(&app),
        [
            "Allowed for this session: git push",
            "Allowed for this session: writing /work/\\u{202e}a.sql",
            "Allowed for this session: reading /work/b.sql",
        ]
    );
}

/// A line of many rows is said on one, cut in the middle.
#[test]
fn a_long_line_is_said_on_one_row() {
    let mut app = app();
    let line = format!("echo start\n{}\necho end", "x".repeat(300));
    app.apply(Asking::about(&line, vec![command("echo", "echo", manual())]).event());
    app.apply(answered(
        "perm_1",
        PermissionDecision::Once,
        ApprovalBy::User,
    ));
    let said = notes(&app).remove(0);
    assert!(said.contains("echo start x"), "{said}");
    assert!(said.ends_with("echo end"), "{said}");
    assert!(said.chars().count() < 110, "{said}");
}

/// The session's own words already say what was refused and by what, so nothing is
/// put in front of them.
#[test]
fn a_refused_call_says_what_was_refused_and_by_what() {
    let mut app = app();
    app.apply(writing(Some("call_1")));
    app.apply(Asking::push().event());
    app.apply(answered(
        "perm_1",
        PermissionDecision::Deny,
        ApprovalBy::User,
    ));
    let reason = "the user refused `git push origin main`: use the fork";
    let told = "Not run: the user refused `git push origin main`: use the fork.";
    app.apply(event(CommittedPayload::ToolVetoed {
        call_id: "call_1".into(),
        plugin: servo_agent_plugin_sdk::PERMISSIONS_ID.to_owned(),
        reason: reason.to_owned(),
        content: Some(told.to_owned()),
    }));
    let said = app.blocks.iter().find_map(|block| match block {
        Block::Failure { problem, hint } => Some((problem.clone(), hint.clone())),
        _ => None,
    });
    assert_eq!(
        said,
        Some((
            told.to_owned(),
            "/permissions shows what decides each command".to_owned()
        ))
    );
    assert_eq!(calls(&app), 0, "nothing ran, so no command is shown as one");
}

pub(crate) fn report(mode: PermissionMode, project: Option<PermissionMode>) -> PermissionReport {
    let mut report = PermissionReport::default();
    report.mode = mode;
    report.project_mode = project.map(|mode| ProjectMode::new(mode, ".servo.json"));
    report
}

/// The row under the field, which names the model first.
pub(crate) fn status_row(app: &mut App) -> String {
    let screen = drawn(app, 100, 24);
    screen.lines().last().unwrap_or_default().to_owned()
}

/// A status line that shows the mode, in place of the one of the default.
pub(crate) fn shows_the_mode(app: &mut App) {
    let mode = RowTemplate::parse("{permission_mode}").expect("a template");
    app.look.rows.statusline = Row::Parts {
        left: vec![RowEntry::Template(mode)],
        center: Vec::new(),
        right: Vec::new(),
    };
}

#[test]
fn the_status_row_shows_the_mode_only_when_a_template_does() {
    let mut app = app();
    app.permitted(&report(PermissionMode::Manual, None));
    assert!(!status_row(&mut app).contains("Manual"));

    shows_the_mode(&mut app);
    assert_eq!(status_row(&mut app).trim(), "Manual");
    app.permitted(&report(PermissionMode::All, None));
    assert_eq!(status_row(&mut app).trim(), "All");
}

#[test]
fn a_mode_change_in_the_log_reaches_the_status_row() {
    let changed = |mode| event(CommittedPayload::PermissionModeChanged { mode });
    let mut app = app();
    shows_the_mode(&mut app);
    app.permitted(&report(PermissionMode::All, Some(PermissionMode::Manual)));
    assert!(app.apply(changed(PermissionMode::Manual)));
    assert_eq!(status_row(&mut app).trim(), "Manual");

    let mut resumed = self::app();
    shows_the_mode(&mut resumed);
    resumed.replay([changed(PermissionMode::Manual)], &[]);
    assert_eq!(status_row(&mut resumed).trim(), "Manual");
}

fn ctrl_p(app: &mut App) -> Action {
    app.key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL))
}

#[test]
fn ctrl_p_asks_for_the_next_mode_whether_or_not_a_turn_runs() {
    let mut app = app();
    app.input.insert("draft");
    assert_eq!(ctrl_p(&mut app), Action::CyclePermissions);
    app.apply(turn_started("turn_1"));
    assert_eq!(ctrl_p(&mut app), Action::CyclePermissions);
    assert_eq!(app.input.text(), "draft");

    app.apply(Asking::push().event());
    assert_eq!(
        ctrl_p(&mut app),
        Action::None,
        "the field does not have the keyboard while a box is up"
    );
}

#[test]
fn the_mode_key_can_be_moved() {
    let (keymap, warnings) =
        crate::keymap_file::from_text(r#"{ "prompt": { "cycle_permissions": "alt+p" } }"#);
    assert!(warnings.is_empty(), "{warnings:?}");
    let mut app = app();
    app.keymap = std::sync::Arc::new(keymap);
    assert_eq!(ctrl_p(&mut app), Action::None);
    assert_eq!(
        app.key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::ALT)),
        Action::CyclePermissions
    );
}

/// A job asks while no turn runs, and the mark that says the surface waits still
/// turns.
#[test]
fn the_waiting_mark_turns_while_the_session_is_idle() {
    let mut app = app();
    assert!(!app.spin(), "an idle surface draws nothing new");
    app.apply(
        Asking {
            call_id: None,
            ..Asking::push()
        }
        .event(),
    );
    let before = app.ticks;
    assert!(app.spin());
    assert!(app.ticks > before);
}

fn refused_by_the_sandbox(guarded: bool, grant: Option<Capabilities>) -> StreamItem {
    event(CommittedPayload::ApprovalRequested {
        approval_id: ApprovalId::from("apr_1"),
        call_id: "call_1".into(),
        detail: Escalation::new(
            Some(1),
            vec![Denial::new("file-write-create", "/opt/out/a")],
            grant,
        )
        .with_guarded(guarded),
    })
}

/// A rule denies one of the files the sandbox stopped, so running without the
/// sandbox would get around the rule.
#[test]
fn a_guarded_rerun_does_not_offer_to_leave_the_sandbox() {
    let grant = Some(Capabilities::new(vec!["/opt/out".to_owned()], None));
    let mut app = app();
    app.apply(refused_by_the_sandbox(true, grant.clone()));
    let screen = drawn(&mut app, 80, 24);
    assert!(!screen.contains("without the sandbox"), "{screen}");
    assert!(screen.contains("Allow once: write /opt/out"), "{screen}");
    assert!(screen.contains("A deny rule covers"), "{screen}");

    app.approval.as_mut().expect("a box").standing.stand();
    press(&mut app, KeyCode::Up);
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        Action::Resolve(ApprovalId::from("apr_1"), ApprovalDecision::AllowOnce),
        "the last choice is the grant"
    );

    let mut open = self::app();
    open.apply(refused_by_the_sandbox(false, grant));
    let screen = drawn(&mut open, 80, 24);
    assert!(screen.contains("Run once without the sandbox"), "{screen}");
}

/// With nothing to grant either, refusing is the one answer, and it can be read
/// and given whether or not the command was scrolled through.
#[test]
fn a_guarded_rerun_with_no_grant_leaves_only_deny() {
    let mut app = app();
    app.apply(event(CommittedPayload::ToolStarted {
        call_id: "call_1".into(),
        description: "running".to_owned(),
        command: "echo line\n".repeat(60),
        timeout_s: 60,
        shell: None,
        allowed: None,
    }));
    app.apply(refused_by_the_sandbox(true, None));
    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("│ Deny"), "{screen}");
    app.approval.as_mut().expect("a box").standing.stand();
    press(&mut app, KeyCode::Down);
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        Action::Resolve(ApprovalId::from("apr_1"), ApprovalDecision::Deny)
    );
}

fn marked(app: &App) -> (usize, Stage) {
    let ask = app.permissions.front().expect("a question");
    (ask.pick, ask.stage)
}

/// Keys are not read as they are typed, so one read before the reader has caught up with
/// the box on screen was typed at what was there before, however long the box has been.
#[test]
fn a_key_typed_before_the_question_was_on_screen_marks_and_takes_nothing() {
    let mut app = app();
    app.apply(Asking::push().event());
    press(&mut app, KeyCode::Down);
    shown(&mut app, 80, 24);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Tab);
    std::thread::sleep(SETTLE);
    assert_eq!(press(&mut app, KeyCode::Enter), Action::None);
    assert_eq!(marked(&app), (0, Stage::Answering));

    app.caught_up();
    press(&mut app, KeyCode::Down);
    assert_eq!(marked(&app), (1, Stage::Answering));
    settle(&mut app);
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        resolve("perm_1", PermissionAnswer::Once)
    );
}

/// The globs are a box of their own: what was typed ahead of it neither changes one nor
/// remembers it.
#[test]
fn the_globs_take_no_key_typed_before_they_were_on_screen() {
    let mut app = standing(Asking::push());
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Down);
    assert_eq!(press(&mut app, KeyCode::Enter), Action::None);
    let glob = |app: &App| {
        let ask = app.permissions.front().expect("a question");
        ask.fields[0].input.text().to_owned()
    };
    let suggested = glob(&app);

    press(&mut app, KeyCode::Char('*'));
    app.paste("*");
    std::thread::sleep(SETTLE);
    assert_eq!(press(&mut app, KeyCode::Enter), Action::None);
    assert_eq!(glob(&app), suggested);

    drawn(&mut app, 80, 24);
    press(&mut app, KeyCode::Char('*'));
    assert_eq!(glob(&app), format!("{suggested}*"));
}

#[test]
fn a_question_another_box_covered_takes_no_key_until_it_is_back_on_screen() {
    let mut app = standing(Asking::push());
    app.apply(refused_by_the_sandbox(false, None));
    drawn(&mut app, 80, 24);
    press(&mut app, KeyCode::Esc);

    press(&mut app, KeyCode::Down);
    assert_eq!(marked(&app), (0, Stage::Answering));
    drawn(&mut app, 80, 24);
    press(&mut app, KeyCode::Down);
    assert_eq!(marked(&app), (1, Stage::Answering));
}

/// A job can ask while lines are still waiting to be sent. Nothing goes past a box: a
/// command among them could put a list of its own over the question, or leave the
/// session that asks.
#[test]
fn a_held_line_waits_while_a_question_is_up() {
    for line in ["/new", "!ls", "fix it"] {
        let mut app = app();
        app.waiting.bar(Ahead::Answer(None));
        app.input.insert(line);
        assert_eq!(press(&mut app, KeyCode::Enter), Action::None);
        app.waiting.unbar();
        app.apply(Asking::push().event());

        assert_eq!(app.release(true), None, "{line}");
        assert!(app.input.is_empty(), "{line} is not given back");

        press(&mut app, KeyCode::Esc);
        assert!(app.release(true).is_some(), "{line}");
    }
}

fn ctrl(app: &mut App, letter: char) -> Action {
    app.key(KeyEvent::new(KeyCode::Char(letter), KeyModifiers::CONTROL))
}

fn on_screen(app: &App) -> Option<&str> {
    app.permissions.front().map(|ask| ask.line.as_str())
}

/// What an agent asks waits for the person to finish what they are writing, and the
/// status row says so meanwhile.
#[test]
fn an_agents_question_waits_until_the_prompt_field_is_empty() {
    let mut app = app();
    type_in(&mut app, "hi");
    app.apply(Asking::by_agent("perm_1", "1", "make a").event());
    app.apply(Asking::by_agent("perm_2", "1", "make b").event());
    app.apply(Asking::by_agent("perm_3", "2.1", "make c").event());

    let screen = drawn(&mut app, 110, 24);
    assert_eq!(on_screen(&app), None);
    assert!(screen.contains("2 agents need permission"), "{screen}");
    assert!(screen.contains("Ctrl+Y Answer"), "{screen}");
    type_in(&mut app, "!");
    assert_eq!(app.input.text(), "hi!", "typing goes on");

    for _ in 0..3 {
        press(&mut app, KeyCode::Backspace);
    }
    let screen = drawn(&mut app, 110, 24);
    assert_eq!(on_screen(&app), Some("make a"));
    assert!(screen.contains("1 of 3"), "{screen}");
}

/// The key takes them all up, over a line that stays as it was.
#[test]
fn the_key_opens_what_agents_ask_and_keeps_the_line() {
    let mut app = app();
    type_in(&mut app, "half a line");
    app.apply(Asking::by_agent("perm_1", "1", "make a").event());
    app.apply(Asking::by_agent("perm_2", "2", "make b").event());

    assert_eq!(ctrl(&mut app, 'y'), Action::None);
    assert_eq!(on_screen(&app), Some("make a"));
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        Action::None,
        "it neither answers a box nobody saw nor sends the line"
    );
    for (id, line) in [("perm_1", "make a"), ("perm_2", "make b")] {
        drawn(&mut app, 80, 24);
        assert_eq!(on_screen(&app), Some(line));
        settle(&mut app);
        assert_eq!(choose(&mut app, 1), resolve(id, PermissionAnswer::Once));
    }
    app.apply(Asking::by_agent("perm_3", "1", "make c").event());
    drawn(&mut app, 80, 24);
    assert_eq!(on_screen(&app), None, "a later one waits again");
    assert_eq!(app.input.text(), "half a line");
}

#[test]
fn the_key_opens_what_waits_when_no_agent_asks() {
    let mut app = app();
    assert_eq!(ctrl(&mut app, 'y'), Action::OpenWaiting);
    app.apply(Asking::by_agent("perm_1", "1", "make a").event());
    type_in(&mut app, "x");
    drawn(&mut app, 80, 24);
    assert_eq!(on_screen(&app), None, "the key was not for this one");
}

#[test]
fn an_agents_question_stays_behind_everything_the_session_asks() {
    let mut app = app();
    app.apply(Asking::by_agent("perm_1", "1", "make a").event());
    app.apply(Asking::push().event());
    drawn(&mut app, 80, 24);
    assert_eq!(on_screen(&app), Some("git push origin main"));

    settle(&mut app);
    press(&mut app, KeyCode::Enter);
    drawn(&mut app, 80, 24);
    assert_eq!(on_screen(&app), Some("make a"));

    let mut app = super::tests::app();
    app.force_stop = true;
    app.apply(Asking::by_agent("perm_1", "1", "make a").event());
    drawn(&mut app, 80, 24);
    assert_eq!(on_screen(&app), None, "a pop-up is open");
}

/// An answer to another question can settle one that is held, and so can the agent
/// going away.
#[test]
fn a_settled_question_is_taken_down_wherever_it_waits() {
    let mut app = app();
    type_in(&mut app, "x");
    app.apply(Asking::by_agent("perm_1", "1", "make a").event());
    app.apply(event(CommittedPayload::PermissionResolved {
        keyed: Vec::new(),
        permission_id: "perm_1".into(),
        answer: PermissionDecision::Deny,
        by: ApprovalBy::Policy,
        reason: Some("the agent stopped waiting".to_owned()),
    }));
    assert!(app.agent_asks.is_empty());
    assert_eq!(app.agents_asking(), 0);
    assert_eq!(
        notes(&app),
        ["Servo refused this for agent 1: make a (the agent stopped waiting)"]
    );
}

/// `Ctrl+C` in the box is about the agent's command and not about the turn that runs
/// behind it.
#[test]
fn interrupting_an_agents_question_refuses_it_and_leaves_the_turn() {
    let mut app = app();
    app.status = crate::app::Status::Working;
    app.apply(Asking::by_agent("perm_1", "1", "make a").event());
    drawn(&mut app, 80, 24);
    assert_eq!(
        ctrl(&mut app, 'c'),
        resolve("perm_1", PermissionAnswer::deny(None))
    );
    assert!(app.status.busy());
}

/// The turn that started the agent can end while the agent works on.
#[test]
fn an_agents_question_outlives_the_turn() {
    let mut app = app();
    app.apply(Asking::by_agent("perm_1", "1", "make a").event());
    app.drop_call_permissions();
    assert_eq!(app.agents_asking(), 1);
}

/// What agent `agent` asks in its call `call`, which is no permission.
fn agents_question(id: &str, agent: &str, call: &str, question: &str) -> StreamItem {
    event(CommittedPayload::QuestionRequested {
        question_id: QuestionId::from(id),
        call_id: format!("{agent}/{call}").as_str().into(),
        question: question.to_owned(),
        title: Some("Web search is paused".to_owned()),
        choices: vec!["Set up a search service".to_owned(), "Continue".to_owned()],
        multiple: false,
        allow_blank: false,
        own_words: false,
        look: servo_agent_plugin_sdk::QuestionLook::default(),
        page: None,
        agent: Some(AskingAgent::new(agent, "researcher")),
        steps: Vec::new(),
        later: false,
    })
}

fn settle_question(app: &mut App) {
    let question = app.question.as_mut().expect("a question");
    question.standing.stand();
}

fn question_on_screen(app: &App) -> Option<&str> {
    app.question.as_ref().map(|question| question.id.as_str())
}

/// It waits as a permission question of an agent does, and among those in their order.
#[test]
fn what_an_agent_asks_waits_for_the_prompt_field_too() {
    let mut app = app();
    type_in(&mut app, "hi");
    app.apply(agents_question("q_1", "2", "call_1", "Go on?"));
    let screen = drawn(&mut app, 110, 24);
    assert_eq!(question_on_screen(&app), None);
    assert!(screen.contains("1 agent needs you"), "{screen}");
    assert!(screen.contains("Ctrl+Y Answer"), "{screen}");
    app.apply(Asking::by_agent("perm_1", "3", "make b").event());
    let screen = drawn(&mut app, 110, 24);
    assert!(screen.contains("2 agents need you"), "{screen}");

    assert_eq!(ctrl(&mut app, 'y'), Action::None);
    let screen = drawn(&mut app, 110, 24);
    assert_eq!(question_on_screen(&app), Some("q_1"));
    assert!(screen.contains("Agent:   2 researcher"), "{screen}");
    settle_question(&mut app);
    assert!(matches!(
        press(&mut app, KeyCode::Enter),
        Action::ResolveQuestion(..)
    ));

    // The next step of the same call comes at once, before what waits.
    app.apply(agents_question("q_2", "2", "call_1", "Which one?"));
    drawn(&mut app, 110, 24);
    assert_eq!(question_on_screen(&app), Some("q_2"));
    app.apply(agents_question("q_3", "4", "call_1", "Go on?"));
    settle_question(&mut app);
    press(&mut app, KeyCode::Enter);
    drawn(&mut app, 110, 24);
    assert_eq!(on_screen(&app), Some("make b"));
    assert_eq!(question_on_screen(&app), None);
    assert_eq!(app.input.text(), "hi");
}

/// Its turn is not the one on screen, so neither that turn's end nor stopping the agent's
/// command takes the other down.
#[test]
fn an_agents_question_and_the_turn_leave_each_other_alone() {
    let mut app = app();
    app.apply(turn_started("turn_1"));
    app.apply(agents_question("q_1", "2", "call_1", "Go on?"));
    drawn(&mut app, 80, 24);
    assert_eq!(question_on_screen(&app), Some("q_1"));
    app.apply(turn_finished("turn_1"));
    assert_eq!(question_on_screen(&app), Some("q_1"));

    app.status = crate::app::Status::Working;
    assert_eq!(
        ctrl(&mut app, 'c'),
        Action::ResolveQuestion(
            "q_1".into(),
            servo_agent_plugin_sdk::QuestionReply::Cancelled
        )
    );
    assert!(app.status.busy());
    assert_eq!(app.agents_asking(), 0);
}

#[test]
fn a_settled_question_of_an_agent_is_taken_down_while_it_waits() {
    let mut app = app();
    type_in(&mut app, "x");
    app.apply(agents_question("q_1", "2", "call_1", "Go on?"));
    app.apply(event(CommittedPayload::QuestionResolved {
        question_id: "q_1".into(),
        outcome: servo_agent_plugin_sdk::QuestionOutcome::Cancelled,
        said: None,
    }));
    assert!(app.agent_asks.is_empty());
    let screen = drawn(&mut app, 80, 24);
    assert!(!screen.contains("needs you"), "{screen}");
}

/// What agents ask stands beside a person who reads the transcript, and one question does not
/// take the place of another there.
#[test]
fn each_question_is_kept_while_the_person_reads() {
    let mut app = app();
    app.said("Something to read.");
    ctrl(&mut app, 'o');
    assert!(app.browses());
    app.apply(agents_question("q_1", "2", "call_1", "Go on?"));
    app.apply(agents_question("q_2", "3", "call_1", "And here?"));
    for _ in 0..3 {
        drawn(&mut app, 110, 24);
    }
    assert_eq!(app.agents_asking(), 2);
    assert_eq!(question_on_screen(&app), Some("q_1"));

    app.apply(event(CommittedPayload::QuestionResolved {
        question_id: QuestionId::from("q_1"),
        outcome: servo_agent_plugin_sdk::QuestionOutcome::Cancelled,
        said: None,
    }));
    drawn(&mut app, 110, 24);
    assert_eq!(question_on_screen(&app), Some("q_2"));
}

#[test]
fn the_question_names_the_view_that_asks() {
    let mut asking = Asking::push();
    asking.view = Some(AskingView::new("Errors\u{202e}", "errors"));
    let mut app = standing(asking);
    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("View:    Errors"), "{screen}");
    assert!(screen.contains(" mcp-errors"), "{screen}");
    assert!(!screen.contains('\u{202e}'), "{screen}");
}
